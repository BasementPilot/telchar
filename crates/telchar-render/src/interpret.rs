//! From the operations of a content stream (ISO 32000-2 Annex A) to what
//! they paint. Whatever is damaged or not possible is left out with a
//! warning, and the rest goes on.

use crate::canvas::{Area, Clip, Item, Picture, Shape, SharedImage};
use crate::changes::hash_of;
use crate::color::{self, Converter, Converters, Devices, Look, Rgb, Space};
use crate::path::{Path, Point, SharedPath, Step};
use crate::raster::Rule;
use crate::stroke::{Cap, Join, Style};
use crate::{RenderFont, Warning};
use telchar_document::{
    ColorSpace, DecodedImage, Document, DrawnFont, DrawnGlyph, IccProfile, Layers, Matrix, Operation, PageInfo, Rect,
    RenderingIntent, parse_damaged_content,
};
use telchar_file::ObjectKey;
use telchar_syntax::{Dictionary, Error, ErrorKind, IndirectBody, Object, ObjectId, Result, Stream};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::Hash;
use std::rc::Rc;
use std::sync::Arc;

/// How deep form XObjects can be nested.
const MAX_DEPTH: usize = 28;
/// How deep `q` can be nested.
const MAX_STATES: usize = 10_000;
const MAX_OPERATIONS: usize = 5_000_000;
const MAX_ITEMS: usize = 2_000_000;
/// The decoded images of a page together, in bytes.
const MAX_IMAGES: usize = 1 << 30;
const MAX_WARNINGS: usize = 100;

const ONE: Matrix = Matrix { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };

fn bad(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidContent, message)
}

#[derive(Debug, Clone)]
struct Color {
    space: Rc<Space>,
    devices: Rc<Devices>,
    values: Rc<[f64]>,
    /// The colour with the parameters of the graphics state. `None` if nothing is painted: patterns, and the colourant `None`
    /// (8.6.6.4).
    rgb: Option<Rgb>,
}

#[derive(Debug, Clone)]
struct TextState {
    font: Option<Rc<LoadedFont>>,
    size: f64,
    character_spacing: f64,
    word_spacing: f64,
    scale: f64,
    leading: f64,
    rise: f64,
    mode: i64,
}

/// The graphics state (8.4).
#[derive(Debug, Clone)]
struct State {
    ctm: Matrix,
    clip: Option<usize>,
    fill: Color,
    stroke: Color,
    look: Look,
    style: Rc<Style>,
    adjusted: bool,
    /// The opacity for filling and for lines.
    alpha: [f64; 2],
    /// The opacity of the groups around.
    group: f64,
    text: TextState,
}

impl State {
    fn new(ctm: Matrix, black: Color, look: Look) -> Self {
        let style =
            Style { width: 1.0, cap: Cap::Butt, join: Join::Miter, miter_limit: 10.0, dashes: Vec::new(), phase: 0.0 };
        let text = TextState {
            font: None,
            size: 0.0,
            character_spacing: 0.0,
            word_spacing: 0.0,
            scale: 1.0,
            leading: 0.0,
            rise: 0.0,
            mode: 0,
        };
        Self {
            ctm,
            clip: None,
            fill: black.clone(),
            stroke: black,
            look,
            style: Rc::new(style),
            adjusted: false,
            alpha: [1.0; 2],
            group: 1.0,
            text,
        }
    }
}

/// A font with the outlines that were necessary so far.
#[derive(Debug)]
struct LoadedFont {
    font: Arc<DrawnFont>,
    /// `None` if a glyph is damaged.
    outlines: RefCell<HashMap<u16, Option<Rc<SharedPath>>>>,
    /// The font of the caller that takes the place of one that is not
    /// embedded.
    substitute: Option<usize>,
}

/// How to recognize a font.
enum FontKey {
    Object(ObjectKey),
    /// A font of a page that is not written.
    Unwritten(Arc<DrawnFont>),
}

impl PartialEq for FontKey {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Object(a), Self::Object(b)) => a == b,
            (Self::Unwritten(a), Self::Unwritten(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

/// What one picture has read and the next one can use again. Whatever it
/// does not use is forgotten.
#[derive(Default)]
pub(crate) struct Cache {
    fonts: Vec<(FontKey, Rc<LoadedFont>)>,
    images: HashMap<ObjectKey, Rc<SharedImage>>,
    /// Images without a key, such as inline images, by a hash of their
    /// samples.
    others: HashMap<u64, Rc<SharedImage>>,
    spaces: Vec<KnownSpace>,
    /// The profile of the caller for DeviceCMYK.
    cmyk: Option<Rc<Space>>,
    converters: Converters,
    last_number: u64,
}

/// A colour space with the object that it was read from.
struct KnownSpace {
    object: Object,
    /// Of all objects that this one refers to.
    keys: Vec<ObjectKey>,
    space: Rc<Space>,
}

impl Cache {
    /// Other options can have other fonts in place of those that are not
    /// embedded.
    pub(crate) fn forget_fonts(&mut self) {
        self.fonts.clear();
    }

    /// Device spaces have the numbers 1, 3 and 4, and 0 stands for nothing.
    fn number(&mut self) -> u64 {
        self.last_number = self.last_number.max(4) + 1;
        self.last_number
    }

    fn image(&mut self, decoded: Decoded) -> Rc<SharedImage> {
        let Decoded { image, intent, is_replaced } = decoded;
        Rc::new(SharedImage { image, intent, is_replaced, number: self.number() })
    }

    fn space(&mut self, space: ColorSpace) -> Rc<Space> {
        Rc::new(Space { space, number: self.number() })
    }
}

/// An image with what its dictionary says about its colours.
struct Decoded {
    image: DecodedImage,
    intent: Option<RenderingIntent>,
    is_replaced: bool,
}

/// A content stream while it is carried out.
struct Run<'r> {
    resources: &'r Dictionary,
    state: State,
    /// With the text matrices, inside of text objects.
    stack: Vec<(State, Matrix, Matrix)>,
    path: Path,
    at: Point,
    start: Point,
    /// The clipping path operator before the next painting operator.
    clip: Option<Rule>,
    in_text: bool,
    matrix: Matrix,
    line: Matrix,
    /// The glyphs that will clip (9.3.6).
    text_clip: Option<Area>,
    spaces: BTreeMap<Vec<u8>, Rc<Space>>,
    devices: Rc<Devices>,
}

pub(crate) struct Interpreter<'d, 'a, 'c> {
    doc: &'d Document<'a>,
    layers: Option<Layers>,
    /// The profiles for device colours on this page.
    output: [Option<Rc<Space>>; 3],
    supplied: &'d [RenderFont],
    /// From the last picture.
    last: Cache,
    /// For the next one.
    cache: &'c mut Cache,
    picture: Picture,
    warnings: Vec<Warning>,
    fonts: BTreeMap<ObjectId, Option<Rc<LoadedFont>>>,
    images: BTreeMap<ObjectId, Option<Rc<SharedImage>>>,
    image_bytes: usize,
    active: BTreeSet<ObjectId>,
    operations: usize,
}

/// The operands, which shall be numbers.
fn numbers<const N: usize>(op: &Operation) -> Result<[f64; N]> {
    let mut out = [0.0; N];
    if op.operands.len() != N {
        return Err(bad(format!("{} needs {N} operands (Annex A)", op.operator_str())));
    }
    for (value, o) in out.iter_mut().zip(&op.operands) {
        *value = o.as_number().ok_or_else(|| bad(format!("{} needs numbers (Annex A)", op.operator_str())))?;
    }
    Ok(out)
}

fn name(op: &Operation) -> Result<&[u8]> {
    let name = op.operands.last().and_then(Object::as_name);
    Ok(name.ok_or_else(|| bad(format!("{} needs a name (Annex A)", op.operator_str())))?.as_bytes())
}

impl<'d, 'a, 'c> Interpreter<'d, 'a, 'c> {
    pub(crate) fn new(doc: &'d Document<'a>, supplied: &'d [RenderFont], cache: &'c mut Cache) -> Self {
        let mut last = std::mem::take(cache);
        cache.last_number = last.last_number;
        cache.converters = std::mem::take(&mut last.converters);
        cache.converters.begin();
        let mut out = Self {
            doc,
            layers: None,
            output: [const { None }; 3],
            supplied,
            last,
            cache,
            picture: Picture::default(),
            warnings: Vec::new(),
            fonts: BTreeMap::new(),
            images: BTreeMap::new(),
            image_bytes: 0,
            active: BTreeSet::new(),
            operations: 0,
        };
        match doc.layers() {
            Ok(layers) => out.layers = layers,
            Err(error) => out.damaged(&error),
        }
        out
    }

    pub(crate) fn warn(&mut self, clause: &'static str, message: impl Into<String>) {
        let warning = Warning { clause, message: message.into() };
        if self.warnings.len() < MAX_WARNINGS && !self.warnings.contains(&warning) {
            self.warnings.push(warning);
        }
    }

    pub(crate) fn damaged(&mut self, error: &Error) {
        self.warn(error.kind.clause(), error.message.clone());
    }

    pub(crate) fn finish(self) -> (Picture, Vec<Warning>) {
        (self.picture, self.warnings)
    }

    /// The content of a page.
    pub(crate) fn page(&mut self, data: &[u8], page: &PageInfo, cmyk: Option<&IccProfile>) {
        if let Err(error) = self.output_intents(page) {
            self.damaged(&error);
        }
        if let (None, Some(profile)) = (&self.output[2], cmyk) {
            self.output[2] = Some(self.profile_of_caller(profile));
        }
        let look = Look { intent: RenderingIntent::RelativeColorimetric, compensates: true };
        let devices = self.devices(&page.resources);
        let black = self.colored(device_space(1), devices, vec![0.0], look);
        self.content(data, &page.resources, State::new(ONE, black, look));
    }

    fn content(&mut self, data: &[u8], resources: &Dictionary, state: State) {
        let (operations, error) = parse_damaged_content(data);
        if let Some(error) = error {
            self.damaged(&error);
        }
        let visible = self.layers.as_ref().map(|l| l.visible_operations(self.doc, resources, &operations)).transpose();
        let visible = visible.unwrap_or_else(|error| {
            self.damaged(&error);
            None
        });
        let devices = self.devices(resources);
        let mut run = Run {
            resources,
            state,
            stack: Vec::new(),
            path: Path::default(),
            at: (0.0, 0.0),
            start: (0.0, 0.0),
            clip: None,
            in_text: false,
            matrix: ONE,
            line: ONE,
            text_clip: None,
            spaces: BTreeMap::new(),
            devices,
        };
        for (i, operation) in operations.iter().enumerate() {
            self.operations += 1;
            if self.operations > MAX_OPERATIONS || self.picture.items.len() > MAX_ITEMS {
                return self.warn("7.8.2", "the page has too many operations to be drawn completely");
            }
            let is_visible = visible.as_ref().is_none_or(|v| v.get(i).copied().unwrap_or(true));
            if let Err(error) = self.operation(&mut run, operation, is_visible) {
                self.damaged(&error);
            }
        }
    }

    fn operation(&mut self, run: &mut Run<'_>, op: &Operation, visible: bool) -> Result<()> {
        let state = &mut run.state;
        match op.operator.as_slice() {
            b"q" => {
                if run.stack.len() >= MAX_STATES {
                    return Err(Error::new(ErrorKind::LimitExceeded, "graphics states are nested too deeply"));
                }
                run.stack.push((run.state.clone(), run.matrix, run.line));
            }
            b"Q" => {
                let Some((state, matrix, line)) = run.stack.pop() else {
                    return Err(bad("Q without q (8.4.2)"));
                };
                run.state = state;
                if run.in_text {
                    (run.matrix, run.line) = (matrix, line);
                }
            }
            b"cm" => {
                let [a, b, c, d, e, f] = numbers(op)?;
                state.ctm = Matrix { a, b, c, d, e, f }.then(&state.ctm);
            }
            b"w" | b"J" | b"j" | b"M" => {
                let [value] = numbers(op)?;
                set_line(Rc::make_mut(&mut state.style), &op.operator, value)?;
            }
            b"d" => match op.operands.as_slice() {
                [Object::Array(dashes), phase] => set_dashes(Rc::make_mut(&mut state.style), dashes, phase)?,
                _ => return Err(bad("d needs an array and a number (Table 56)")),
            },
            b"ri" => {
                state.look.intent = intent_of(name(op)?);
                self.color_again(state);
            }
            b"gs" => self.graphics_state(run, name(op)?)?,
            b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re" => construct(run, op)?,
            b"W" => run.clip = Some(Rule::NonZero),
            b"W*" => run.clip = Some(Rule::EvenOdd),
            b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"n" => {
                self.paint(run, op.operator.as_slice(), visible);
            }
            b"g" | b"G" | b"rg" | b"RG" | b"k" | b"K" => {
                let space = device_space(op.operands.len());
                let values = op.operands.iter().filter_map(Object::as_number).collect();
                *color_of(state, op) = self.colored(space, Rc::clone(&run.devices), values, state.look);
            }
            b"cs" | b"CS" => {
                let space = self.color_space(run, name(op)?)?;
                let values = color::initial(&space.space);
                let color = self.colored(space, Rc::clone(&run.devices), values, run.state.look);
                *color_of(&mut run.state, op) = color;
            }
            b"sc" | b"scn" | b"SC" | b"SCN" => {
                let Color { space: shared, devices, .. } = color_of(state, op).clone();
                let space = &shared.space;
                let values: Vec<f64> = op.operands.iter().filter_map(Object::as_number).collect();
                if !matches!(space, ColorSpace::Pattern(_)) && values.len() != space.components() {
                    return Err(bad(format!("a colour in {} needs {} numbers", space.family(), space.components())));
                }
                *color_of(state, op) = self.colored(shared, devices, values, state.look);
            }
            b"sh" if visible => self.warn("8.7.4.2", "shadings are not drawn yet"),
            b"Do" => self.x_object(run, name(op)?, visible)?,
            b"BI" => {
                if let Some(mut image) = op.inline_image().filter(|_| visible) {
                    self.name_resource(run, &mut image)?;
                    let image = self.decoded(&image)?;
                    let image = self.other_image(image);
                    self.image(run, &image);
                }
            }
            b"BT" | b"ET" | b"Tc" | b"Tw" | b"Tz" | b"TL" | b"Ts" | b"Tr" | b"Tf" | b"Td" | b"TD" | b"Tm" | b"T*"
            | b"Tj" | b"TJ" | b"'" | b"\"" => self.text(run, op, visible)?,
            _ => {}
        }
        Ok(())
    }

    /// A category of resources (Table 34).
    fn resource(&self, resources: &Dictionary, category: &str, name: &[u8]) -> Result<Object> {
        let category = resources.get(category).map(|o| self.doc.file().resolve(o)).transpose()?;
        let found = category.as_ref().and_then(Object::as_dictionary).and_then(|d| d.get_bytes(name)).cloned();
        found.ok_or_else(|| bad(format!("the resource {} does not exist (7.8.3)", String::from_utf8_lossy(name))))
    }

    fn dictionary(&self, object: &Object) -> Result<Dictionary> {
        match self.doc.file().resolve(object)? {
            Object::Dictionary(dict) => Ok(dict),
            _ => Err(bad("a resource shall be a dictionary (7.8.3)")),
        }
    }

    fn entry(&self, dict: &Dictionary, key: &str) -> Result<Object> {
        dict.get(key).map_or(Ok(Object::Null), |o| self.doc.file().resolve(o))
    }

    fn numbers(&self, dict: &Dictionary, key: &str) -> Result<Vec<f64>> {
        let items = self.entry(dict, key)?;
        let items = items.as_array().unwrap_or_default().iter();
        Ok(items
            .map(|o| Ok(self.doc.file().resolve(o)?.as_number()))
            .collect::<Result<Option<_>>>()?
            .unwrap_or_default())
    }

    // Graphics state

    /// Parameter dictionaries (8.4.5).
    fn graphics_state(&mut self, run: &mut Run<'_>, name: &[u8]) -> Result<()> {
        let dict = self.dictionary(&self.resource(run.resources, "ExtGState", name)?)?;
        let style = Rc::make_mut(&mut run.state.style);
        for (key, operator) in [("LW", "w"), ("LC", "J"), ("LJ", "j"), ("ML", "M")] {
            if let Some(value) = self.entry(&dict, key)?.as_number() {
                set_line(style, operator.as_bytes(), value)?;
            }
        }
        if let Object::Array(dash) = self.entry(&dict, "D")?
            && let [lengths, phase] = dash.as_slice()
            && let Object::Array(lengths) = self.doc.file().resolve(lengths)?
        {
            set_dashes(style, &lengths, &self.doc.file().resolve(phase)?)?;
        }
        if let Object::Array(font) = self.entry(&dict, "Font")?
            && let [font, size] = font.as_slice()
        {
            run.state.text.size = self.doc.file().resolve(size)?.as_number().unwrap_or(0.0);
            run.state.text.font = self.font(font)?;
        }
        if let Object::Boolean(adjusted) = self.entry(&dict, "SA")? {
            run.state.adjusted = adjusted;
        }
        for (key, alpha) in ["ca", "CA"].into_iter().zip(&mut run.state.alpha) {
            if let Some(value) = self.entry(&dict, key)?.as_number() {
                *alpha = value.clamp(0.0, 1.0);
            }
        }
        if let Object::Name(intent) = self.entry(&dict, "RI")? {
            run.state.look.intent = intent_of(intent.as_bytes());
        }
        if let Object::Name(compensation) = self.entry(&dict, "UseBlackPtComp")? {
            // `Default` leaves it to the program (8.6.5.9).
            run.state.look.compensates = compensation != "OFF";
        }
        self.color_again(&mut run.state);
        let is_normal = |o: &Object| o.as_name().is_some_and(|n| *n == "Normal" || *n == "Compatible");
        match self.entry(&dict, "BM")? {
            Object::Null => {}
            Object::Array(modes) if modes.first().is_some_and(is_normal) => {}
            mode if is_normal(&mode) => {}
            _ => self.warn("11.3.5", "blend modes other than Normal are not drawn yet"),
        }
        if self.entry(&dict, "SMask")?.as_dictionary().is_some() {
            self.warn("11.6.5.1", "soft masks of the graphics state are not drawn yet");
        }
        if [self.entry(&dict, "OP")?, self.entry(&dict, "op")?].contains(&Object::Boolean(true)) {
            self.warn("8.6.7", "overprinting is not shown");
        }
        Ok(())
    }

    fn color_space(&mut self, run: &mut Run<'_>, name: &[u8]) -> Result<Rc<Space>> {
        if let Some(space) = run.spaces.get(name) {
            return Ok(Rc::clone(space));
        }
        let space = match name {
            b"DeviceGray" => device_space(1),
            b"DeviceRGB" => device_space(3),
            b"DeviceCMYK" => device_space(4),
            b"Pattern" => self.cache.space(ColorSpace::Pattern(None)),
            _ => self.space(&self.resource(run.resources, "ColorSpace", name)?)?,
        };
        run.spaces.insert(name.to_vec(), Rc::clone(&space));
        Ok(space)
    }

    /// A colour space that is read only once, as long as it stays the same.
    fn space(&mut self, object: &Object) -> Result<Rc<Space>> {
        let mut ids = Vec::new();
        references(object, &mut ids);
        let keys: Option<Vec<ObjectKey>> = ids.into_iter().map(|id| self.doc.file().object_key(id)).collect();
        let is_same = |known: &&KnownSpace| keys.as_ref() == Some(&known.keys) && known.object == *object;
        if let Some(known) = self.cache.spaces.iter().find(is_same) {
            return Ok(Rc::clone(&known.space));
        }
        let space = if let Some(known) = self.last.spaces.iter().find(is_same) {
            Rc::clone(&known.space)
        } else {
            match self.doc.color_space(object) {
                Ok(space) => self.cache.space(space),
                // It is not kept, so that the warning comes again with the
                // next picture.
                Err(error) => {
                    let space = self.in_place_of_profile(object).ok_or_else(|| error.clone())?;
                    self.damaged(&error);
                    return Ok(self.cache.space(space));
                }
            }
        };
        if let Some(keys) = keys {
            self.cache.spaces.push(KnownSpace { object: object.clone(), keys, space: Rc::clone(&space) });
        }
        Ok(space)
    }

    /// The space for programs that cannot process a profile (Table 65).
    fn in_place_of_profile(&self, object: &Object) -> Option<ColorSpace> {
        let object = self.doc.file().resolve(object).ok()?;
        let [family, stream] = object.as_array()? else { return None };
        if self.doc.file().resolve(family).ok()? != Object::name("ICCBased") {
            return None;
        }
        let dict = self.doc.file().get_dictionary(stream.as_reference()?).ok()?;
        let alternate = dict.get("Alternate").and_then(|alternate| self.doc.color_space(alternate).ok());
        let count = self.entry(&dict, "N").ok()?.as_integer()?;
        alternate.or(match count {
            1 => Some(ColorSpace::DeviceGray),
            3 => Some(ColorSpace::DeviceRgb),
            4 => Some(ColorSpace::DeviceCmyk),
            _ => None,
        })
    }

    /// The meaning of device colours with these resources (8.6.5.6).
    fn devices(&mut self, resources: &Dictionary) -> Rc<Devices> {
        let mut out = Devices { output: self.output.clone(), ..Devices::default() };
        let spaces = self.entry(resources, "ColorSpace").unwrap_or(Object::Null);
        for (i, key) in ["DefaultGray", "DefaultRGB", "DefaultCMYK"].into_iter().enumerate() {
            let Some(object) = spaces.as_dictionary().and_then(|d| d.get(key)) else { continue };
            match self.space(object) {
                Ok(space) if is_default(&space.space, [1, 3, 4][i]) => out.defaults[i] = Some(space),
                Ok(_) => self.warn("8.6.5.6", format!("{key} is not a space for these colours")),
                Err(error) => self.damaged(&error),
            }
        }
        Rc::new(out)
    }

    /// The first profile for each kind of device (14.11.5). The standard
    /// leaves the choice to the program.
    fn output_intents(&mut self, page: &PageInfo) -> Result<()> {
        let file = self.doc.file();
        let of_page = self.entry(&page.dict, "OutputIntents")?;
        let intents = if of_page == Object::Null { self.entry(self.doc.catalog(), "OutputIntents")? } else { of_page };
        for intent in intents.as_array().unwrap_or_default() {
            let Object::Dictionary(intent) = file.resolve(intent)? else { continue };
            let Some(id) = intent.get_reference("DestOutputProfile") else { continue };
            let index = match self.entry(&file.get_dictionary(id)?, "N")?.as_integer() {
                Some(1) => 0,
                Some(3) => 1,
                Some(4) => 2,
                _ => continue,
            };
            if self.output[index].is_none() {
                let space = self.space(&Object::Array(vec![Object::name("ICCBased"), id.into()]))?;
                self.output[index] = Some(space).filter(|s| matches!(s.space, ColorSpace::IccBased(_)));
            }
        }
        Ok(())
    }

    fn profile_of_caller(&mut self, profile: &IccProfile) -> Rc<Space> {
        let is_same = |known: &Rc<Space>| match &known.space {
            ColorSpace::IccBased(known) => std::ptr::eq(known.data(), profile.data()),
            _ => false,
        };
        let known = self.last.cmyk.take().filter(is_same);
        let space = known.unwrap_or_else(|| self.cache.space(ColorSpace::IccBased(profile.clone())));
        self.cache.cmyk = Some(Rc::clone(&space));
        space
    }

    fn colored(&mut self, space: Rc<Space>, devices: Rc<Devices>, values: Vec<f64>, look: Look) -> Color {
        let rgb = self.rgb(&space, &devices, &values, look);
        Color { space, devices, values: values.into(), rgb }
    }

    /// Converts the current colours again after a parameter has changed.
    fn color_again(&mut self, state: &mut State) {
        for color in [&mut state.fill, &mut state.stroke] {
            color.rgb = self.rgb(&color.space, &color.devices, &color.values, state.look);
        }
    }

    fn rgb(&mut self, space: &Space, devices: &Devices, values: &[f64], look: Look) -> Option<Rgb> {
        match &space.space {
            ColorSpace::Pattern(_) => return None,
            ColorSpace::Separation { name, .. } if *name == "None" => return None,
            ColorSpace::DeviceN(n) if n.names.iter().all(|name| *name == "None") => return None,
            _ => {}
        }
        let converter = self.cache.converters.get(&space.space, space.number, devices, look);
        self.check(&converter);
        Some(converter.rgb(values))
    }

    fn check(&mut self, converter: &Converter) {
        if !converter.is_exact {
            self.warn("8.6.5.5", "an ICC profile is damaged, its alternate colour space is used");
        }
    }

    fn decoded(&self, stream: &Stream) -> Result<Decoded> {
        let image = self.doc.decoded_image(stream)?;
        let intent = self.entry(&stream.dict, "Intent")?;
        let space = self.entry(&stream.dict, "ColorSpace")?;
        // Device spaces are names, and not arrays.
        let is_replaced = space.as_array().is_some() && image.color_space.as_ref().is_some_and(ColorSpace::is_device);
        Ok(Decoded { image, intent: intent.as_name().map(|n| intent_of(n.as_bytes())), is_replaced })
    }

    // Paths

    fn add(&mut self, state: &State, shape: Shape, matrix: Matrix, stroke: bool) {
        let color = if stroke { &state.stroke } else { &state.fill };
        let Some(rgb) = color.rgb else {
            if matches!(color.space.space, ColorSpace::Pattern(_)) {
                self.warn("8.7", "patterns are not drawn yet");
            }
            return;
        };
        let opacity = state.alpha[usize::from(stroke)] * state.group;
        self.picture.items.push(Item { shape, matrix, color: rgb, opacity, clip: state.clip });
    }

    fn clip(&mut self, state: &mut State, area: Area) {
        self.picture.clips.push(Clip { outer: state.clip, area });
        state.clip = Some(self.picture.clips.len() - 1);
    }

    fn paint(&mut self, run: &mut Run<'_>, operator: &[u8], visible: bool) {
        if matches!(operator, b"s" | b"b" | b"b*") {
            run.path.steps.push(Step::Close);
        }
        let path = std::mem::take(&mut run.path).shared();
        let clip = run.clip.take();
        if visible && !path.steps.is_empty() {
            let rule = match operator {
                b"f" | b"F" | b"B" | b"b" => Some(Rule::NonZero),
                b"f*" | b"B*" | b"b*" => Some(Rule::EvenOdd),
                _ => None,
            };
            let matrix = run.state.ctm;
            if let Some(rule) = rule {
                self.add(&run.state, Shape::Fill { path: Rc::clone(&path), rule }, matrix, false);
            }
            if matches!(operator, b"S" | b"s" | b"B" | b"B*" | b"b" | b"b*") {
                let (style, adjusted) = (Rc::clone(&run.state.style), run.state.adjusted);
                self.add(&run.state, Shape::Stroke { path: Rc::clone(&path), style, adjusted }, matrix, true);
            }
        }
        if let Some(rule) = clip {
            let area = vec![(path, run.state.ctm, rule)];
            self.clip(&mut run.state, area);
        }
    }

    // External objects

    fn x_object(&mut self, run: &mut Run<'_>, name: &[u8], visible: bool) -> Result<()> {
        if !visible {
            return Ok(());
        }
        let object = self.resource(run.resources, "XObject", name)?;
        let id = object.as_reference().ok_or_else(|| bad("an XObject shall be a stream (8.8)"))?;
        if let Some(image) = self.images.get(&id).cloned() {
            if let Some(image) = image {
                self.image(run, &image);
            }
            return Ok(());
        }
        let key = self.doc.file().object_key(id);
        if let Some(image) = key.as_ref().and_then(|key| self.last.images.get(key)).cloned() {
            return self.add_image(run, id, key, image);
        }
        let Some(IndirectBody::Stream(stream)) = self.doc.file().get(id)? else {
            return Err(bad("an XObject shall be a stream (8.8)"));
        };
        let subtype = self.entry(&stream.dict, "Subtype")?;
        match subtype.as_name().map(telchar_syntax::Name::as_bytes) {
            Some(b"Image") => {
                // Damaged images give only one warning.
                self.images.insert(id, None);
                let image = self.decoded(&stream)?;
                let image = if key.is_some() { self.cache.image(image) } else { self.other_image(image) };
                self.add_image(run, id, key, image)
            }
            Some(b"Form") => self.form(run, id, &stream),
            _ => Err(bad("an XObject shall be an image or a form (8.8)")),
        }
    }

    /// Paints an image object for the first time on this page.
    fn add_image(&mut self, run: &Run<'_>, id: ObjectId, key: Option<ObjectKey>, image: Rc<SharedImage>) -> Result<()> {
        self.images.insert(id, None);
        self.image_bytes += image.image.data.len();
        if self.image_bytes > MAX_IMAGES {
            return Err(Error::new(ErrorKind::LimitExceeded, "the images of the page are too large together"));
        }
        self.images.insert(id, Some(Rc::clone(&image)));
        if let Some(key) = key {
            self.cache.images.insert(key, Rc::clone(&image));
        }
        self.image(run, &image);
        Ok(())
    }

    /// An image without a key. It is compared with those of the last picture.
    fn other_image(&mut self, decoded: Decoded) -> Rc<SharedImage> {
        let image = &decoded.image;
        let hash = hash_of(|to| (image.width, image.height, &image.data).hash(to));
        let same = [&self.cache.others, &self.last.others].into_iter().find_map(|images| {
            let is_same = |old: &&Rc<SharedImage>| {
                old.image == *image && old.intent == decoded.intent && old.is_replaced == decoded.is_replaced
            };
            let found = images.get(&hash).filter(is_same);
            found.cloned()
        });
        let shared = same.unwrap_or_else(|| self.cache.image(decoded));
        self.cache.others.insert(hash, Rc::clone(&shared));
        shared
    }

    fn form(&mut self, run: &Run<'_>, id: ObjectId, form: &Stream) -> Result<()> {
        if self.active.len() >= MAX_DEPTH {
            return Err(Error::new(ErrorKind::LimitExceeded, "form XObjects are nested too deeply"));
        }
        let mut state = run.state.clone();
        if let &[a, b, c, d, e, f] = self.numbers(&form.dict, "Matrix")?.as_slice() {
            state.ctm = Matrix { a, b, c, d, e, f }.then(&state.ctm);
        }
        if let &[a, b, c, d] = self.numbers(&form.dict, "BBox")?.as_slice() {
            let area = vec![(Path::rect(&Rect::new(a, b, c, d)).shared(), state.ctm, Rule::NonZero)];
            self.clip(&mut state, area);
        }
        if self.entry(&form.dict, "Group")?.as_dictionary().is_some() {
            if state.alpha[0] < 1.0 {
                self.warn("11.4", "the objects of a transparency group are drawn one by one");
            }
            // The group as a whole has the opacity (11.6.6).
            state.group *= state.alpha[0];
            state.alpha = [1.0; 2];
        }
        // Old files let forms use the resources of the page.
        let own = match self.entry(&form.dict, "Resources")? {
            Object::Dictionary(own) => own,
            _ => run.resources.clone(),
        };
        let data = self.doc.stream_data(form)?;
        if !self.active.insert(id) {
            return Err(bad(format!("the form XObject {id} contains itself (8.10.1)")));
        }
        self.content(&data, &own, state);
        self.active.remove(&id);
        Ok(())
    }

    /// The colour space of an inline image can be the name of a resource
    /// (8.9.7).
    fn name_resource(&self, run: &Run<'_>, image: &mut Stream) -> Result<()> {
        if let Some(name) = image.dict.get_name("ColorSpace").cloned()
            && !matches!(name.as_bytes(), b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK")
        {
            image.dict.set("ColorSpace", self.resource(run.resources, "ColorSpace", name.as_bytes())?);
        }
        Ok(())
    }

    fn image(&mut self, run: &Run<'_>, image: &Rc<SharedImage>) {
        if image.is_replaced {
            self.warn("8.6.5.5", "an image has an ICC profile that cannot be used");
        }
        let matrix = run.state.ctm;
        match &image.image.color_space {
            None => self.add(&run.state, Shape::Stencil(Rc::clone(image)), matrix, false),
            Some(space) => {
                let compensates = run.state.look.compensates;
                let look = Look { intent: image.intent.unwrap_or(run.state.look.intent), compensates };
                let converter = self.cache.converters.get(space, image.number, &run.devices, look);
                self.check(&converter);
                let opacity = run.state.alpha[0] * run.state.group;
                let shape = Shape::Image(Rc::clone(image), converter);
                self.picture.items.push(Item { shape, matrix, color: [0; 3], opacity, clip: run.state.clip });
            }
        }
    }

    // Text

    fn text(&mut self, run: &mut Run<'_>, op: &Operation, visible: bool) -> Result<()> {
        let text = &mut run.state.text;
        match op.operator.as_slice() {
            b"BT" => {
                run.in_text = true;
                (run.matrix, run.line) = (ONE, ONE);
            }
            b"ET" => {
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

    /// The font of a resource; `None` if it is damaged.
    fn font(&mut self, object: &Object) -> Result<Option<Rc<LoadedFont>>> {
        let id = object.as_reference();
        if let Some(font) = id.and_then(|id| self.fonts.get(&id)) {
            return Ok(font.clone());
        }
        if let Some(id) = id {
            self.fonts.insert(id, None);
        }
        let unwritten = id.and_then(|id| self.doc.unwritten_font(id)).map(Arc::clone);
        let key = match &unwritten {
            Some(font) => Some(FontKey::Unwritten(Arc::clone(font))),
            None => id.and_then(|id| self.doc.file().object_key(id)).map(FontKey::Object),
        };
        let known = key.as_ref().and_then(|key| self.last.fonts.iter().find(|(old, _)| old == key));
        let font = match known {
            Some((_, font)) => Rc::clone(font),
            None => {
                let font = match unwritten {
                    Some(font) => font,
                    None => Arc::new(DrawnFont::read(self.doc, &self.dictionary(object)?)?),
                };
                let substitute = if font.is_embedded() || font.is_type3() { None } else { self.substitute(&font) };
                Rc::new(LoadedFont { font, outlines: RefCell::default(), substitute })
            }
        };
        if font.font.is_type3() {
            self.warn("9.6.4", "Type 3 fonts are not drawn yet, boxes show where the text is");
        } else if !font.font.is_embedded() {
            let is_boxes = font.substitute.is_none();
            let what = if is_boxes { "boxes show where the text is" } else { "another font is used" };
            self.warn("9.9", format!("the font {} is not embedded, {what}", font.font.name()));
        }
        if let Some(key) = key {
            self.cache.fonts.push((key, Rc::clone(&font)));
        }
        if let Some(id) = id {
            self.fonts.insert(id, Some(Rc::clone(&font)));
        }
        Ok(Some(font))
    }

    /// The font of the caller in place of one that is not embedded.
    fn substitute(&self, font: &DrawnFont) -> Option<usize> {
        let is_named = |f: &RenderFont| f.name.as_ref().is_some_and(|n| n.eq_ignore_ascii_case(font.name()));
        let named = self.supplied.iter().position(is_named);
        named.or_else(|| self.supplied.iter().position(|f| f.name.is_none()))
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
        for item in items {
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
        if text.mode != 3 && (visible || text.mode >= 4) {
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
                    if !is_blank && visible {
                        self.mark(&run.state, glyph, matrix);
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
                if visible && matches!(mode, 0 | 2 | 4 | 6) {
                    let shape = Shape::Fill { path: Rc::clone(&path), rule: Rule::NonZero };
                    self.add(&run.state, shape, device, false);
                }
                if visible && matches!(mode, 1 | 2 | 5 | 6) {
                    // The line width is in user space.
                    let path = path.transformed(&user).shared();
                    let (style, adjusted) = (Rc::clone(&run.state.style), run.state.adjusted);
                    self.add(&run.state, Shape::Stroke { path, style, adjusted }, run.state.ctm, true);
                }
                if mode >= 4
                    && let Some(area) = &mut run.text_clip
                {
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
                out.push((Path::of_outline(&outline).shared(), position));
            }
            width += f64::from(font.advance(number)) / em;
        }
        let is_vertical = glyph.origin != (0.0, 0.0);
        let narrow = if is_vertical || width <= glyph.advance || width == 0.0 { 1.0 } else { glyph.advance / width };
        let fitted = Matrix { a: narrow, b: 0.0, c: 0.0, d: 1.0, e: -glyph.origin.0, f: -glyph.origin.1 };
        out.into_iter().map(|(path, position)| (path, position.then(&fitted))).collect()
    }

    /// A light box in place of a glyph whose shape is not known.
    fn mark(&mut self, state: &State, glyph: &DrawnGlyph, matrix: &Matrix) {
        let area = &glyph.area;
        let (low, high) = if glyph.origin == (0.0, 0.0) { (0.0, 0.5) } else { (area.lly, area.ury) };
        let space = area.width() * 0.05;
        let rect = Rect { llx: area.llx + space, lly: low, urx: area.urx - space, ury: high };
        let shape = Shape::Fill { path: Path::rect(&rect).shared(), rule: Rule::NonZero };
        let mut light = state.clone();
        light.group *= 0.3;
        self.add(&light, shape, matrix.then(&state.ctm), false);
    }
}

/// Unknown names are relative colorimetric (8.6.5.8).
fn intent_of(name: &[u8]) -> RenderingIntent {
    match name {
        b"AbsoluteColorimetric" => RenderingIntent::AbsoluteColorimetric,
        b"Saturation" => RenderingIntent::Saturation,
        b"Perceptual" => RenderingIntent::Perceptual,
        _ => RenderingIntent::RelativeColorimetric,
    }
}

fn device_space(components: usize) -> Rc<Space> {
    let (space, number) = match components {
        1 => (ColorSpace::DeviceGray, 1),
        3 => (ColorSpace::DeviceRgb, 3),
        _ => (ColorSpace::DeviceCmyk, 4),
    };
    Rc::new(Space { space, number })
}

/// Whether a space can be the default for a device space (8.6.5.6).
fn is_default(space: &ColorSpace, components: usize) -> bool {
    let is_other = space.is_lab() || matches!(space, ColorSpace::Indexed { .. } | ColorSpace::Pattern(_));
    !is_other && space.components() == components
}

fn references(object: &Object, out: &mut Vec<ObjectId>) {
    match object {
        Object::Reference(id) => out.push(*id),
        Object::Array(items) => items.iter().for_each(|o| references(o, out)),
        Object::Dictionary(d) => d.iter().for_each(|(_, o)| references(o, out)),
        _ => {}
    }
}

fn color_of<'s>(state: &'s mut State, op: &Operation) -> &'s mut Color {
    if op.operator[0].is_ascii_uppercase() { &mut state.stroke } else { &mut state.fill }
}

fn next_line(run: &mut Run<'_>, x: f64, y: f64) {
    run.line = Matrix::translate(x, y).then(&run.line);
    run.matrix = run.line;
}

fn set_line(style: &mut Style, operator: &[u8], value: f64) -> Result<()> {
    match (operator, value as i64) {
        (b"w", _) if value >= 0.0 => style.width = value,
        (b"M", _) if value > 0.0 => style.miter_limit = value,
        (b"J", 0) => style.cap = Cap::Butt,
        (b"J", 1) => style.cap = Cap::Round,
        (b"J", 2) => style.cap = Cap::Square,
        (b"j", 0) => style.join = Join::Miter,
        (b"j", 1) => style.join = Join::Round,
        (b"j", 2) => style.join = Join::Bevel,
        _ => return Err(bad(format!("{value} is not valid for {} (8.4.3)", String::from_utf8_lossy(operator)))),
    }
    Ok(())
}

fn set_dashes(style: &mut Style, dashes: &[Object], phase: &Object) -> Result<()> {
    let lengths: Option<Vec<f64>> = dashes.iter().map(Object::as_number).collect();
    let lengths = lengths.filter(|l| l.iter().all(|&v| v >= 0.0) && (l.is_empty() || l.iter().any(|&v| v > 0.0)));
    style.dashes = lengths.ok_or_else(|| bad("the lengths of dashes shall not be negative or all 0 (8.4.3.6)"))?;
    style.phase = phase.as_number().unwrap_or(0.0);
    Ok(())
}

/// Path construction operators (Table 58).
fn construct(run: &mut Run<'_>, op: &Operation) -> Result<()> {
    let steps = &mut run.path.steps;
    match op.operator.as_slice() {
        b"m" => {
            let [x, y] = numbers(op)?;
            run.start = (x, y);
            run.at = run.start;
            steps.push(Step::Move(run.at));
        }
        b"re" => {
            let [x, y, w, h] = numbers(op)?;
            run.start = (x, y);
            run.at = run.start;
            run.path.add_rect(x, y, w, h);
        }
        b"h" => {
            run.at = run.start;
            steps.push(Step::Close);
        }
        _ if steps.is_empty() => return Err(bad("a path shall begin with m or re (8.5.2.1)")),
        b"l" => {
            let [x, y] = numbers(op)?;
            run.at = (x, y);
            steps.push(Step::Line(run.at));
        }
        kind => {
            let (a, b, c) = if kind == b"c" {
                let [a, b, c, d, e, f] = numbers(op)?;
                ((a, b), (c, d), (e, f))
            } else {
                let [a, b, c, d] = numbers(op)?;
                if kind == b"v" { (run.at, (a, b), (c, d)) } else { ((a, b), (c, d), (c, d)) }
            };
            run.at = c;
            steps.push(Step::Curve(a, b, c));
        }
    }
    Ok(())
}

/// Reads the outlines that are missing for some glyphs, all at once.
fn load_outlines(font: &LoadedFont, shown: &[(DrawnGlyph, Matrix)]) {
    let mut outlines = font.outlines.borrow_mut();
    let used: BTreeSet<u16> = shown.iter().filter_map(|(g, _)| g.glyph).collect();
    let missing: Vec<u16> = used.into_iter().filter(|g| !outlines.contains_key(g)).collect();
    if !missing.is_empty() {
        let found = font.font.outlines(&missing);
        outlines.extend(missing.into_iter().zip(found.iter().map(|o| Some(Path::of_outline(o.as_ref()?).shared()))));
    }
}
