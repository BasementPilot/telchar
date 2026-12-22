//! From the operations of a content stream (ISO 32000-2 Annex A) to what
//! they paint. Whatever is damaged or not possible is left out with a
//! warning, and the rest goes on.

use crate::changes::hash_of;
use crate::color::{self, Blending, Converter, Converters, Devices, Ink, Inks, Look, Space};
use crate::path::PathExt as _;
use crate::path::{Path, Point, SharedPath, Step};
use crate::picture::{Area, Clip, Effect, Group, Item, Paint, Picture, Shape, SharedImage, SoftMask};
use crate::{Purpose, RenderFont, RenderOptions, Warning};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::Hash;
use std::rc::Rc;
use std::sync::Arc;
use telchar_document::coverage::blend::Mode;
use telchar_document::coverage::raster::Rule;
use telchar_document::coverage::stroke::{Cap, Join, Style};
use telchar_document::{
    ColorSpace, DecodedImage, Document, DrawnFont, DrawnGlyph, IccProfile, LayerContext, LayerEvent, Layers, Matrix,
    Operation, PageInfo, Rect, RenderingIntent, parse_damaged_content,
};
use telchar_file::ObjectKey;
use telchar_syntax::{Dictionary, Error, ErrorKind, IndirectBody, Object, ObjectId, Result, Stream};

/// How deep form XObjects can be nested.
const MAX_DEPTH: usize = 28;
/// How deep `q` can be nested.
const MAX_STATES: usize = 10_000;
const MAX_OPERATIONS: usize = 5_000_000;
const MAX_ITEMS: usize = 2_000_000;
/// The content of the page and of all forms, each time it is carried out.
const MAX_BYTES: usize = 1_000_000_000;
/// A soft mask needs as much memory as this many operations.
const OPERATIONS_OF_MASK: usize = 100;
/// The decoded images of a page together, in bytes.
const MAX_IMAGES: usize = 1 << 30;
const MAX_WARNINGS: usize = 100;

mod annotations;
mod groups;
mod patterns;
mod resources;
mod text;

use groups::KnownMask;
use patterns::{KnownPattern, KnownShading, PatternKey};
use resources::{Decoded, FontKey, KnownSpace, LoadedFont};

const ONE: Matrix = Matrix { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };
/// How the colours at the beginning of a page are converted.
const LIKE_PAGES: Look = Look { intent: RenderingIntent::RelativeColorimetric, compensates: true };

fn bad(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidContent, message)
}

#[derive(Debug, Clone)]
struct Color {
    space: Rc<Space>,
    devices: Rc<Devices>,
    values: Rc<[f64]>,
    /// The colour with the parameters of the graphics state, in the space
    /// where colours are mixed. `None` for patterns, and if nothing is
    /// painted: with the colourant `None` (8.6.6.4).
    ink: Option<Rc<[f32]>>,
    pattern: Option<Rc<PatternOf>>,
}

/// A pattern as a colour.
#[derive(Debug)]
struct PatternOf {
    object: Object,
    /// The state at the beginning of the content stream (11.6.7).
    initial: Rc<State>,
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
    mode: Mode,
    mask: Option<Rc<SoftMask>>,
    /// `AIS`: whether the opacity and the mask are shape.
    is_shape: bool,
    /// `op` and `OP`: whether filling and lines keep the inks that they say
    /// nothing about (8.6.7).
    overprint: [bool; 2],
    /// `OPM` 1: a value of 0 in DeviceCMYK says nothing as well.
    nonzero: bool,
    /// `TK`: whether the glyphs of a text object do not show through each
    /// other (9.3.8).
    text_knockout: bool,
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
            mode: Mode::Normal,
            mask: None,
            is_shape: false,
            overprint: [false; 2],
            nonzero: false,
            text_knockout: true,
            text,
        }
    }

    /// What a group or a pattern begins with (11.6.6, 11.6.7).
    fn without_transparency(mut self) -> Self {
        (self.alpha, self.mode, self.mask) = ([1.0; 2], Mode::Normal, None);
        self
    }

    fn is_transparent(&self) -> bool {
        self.alpha != [1.0; 2] || self.mode != Mode::Normal || self.mask.is_some()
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
    shadings: Vec<Rc<KnownShading>>,
    /// Whether the last page had transparency.
    is_transparent: bool,
    /// The spot colours of the last proof.
    inks: Rc<Inks>,
    /// The profile of the caller for DeviceCMYK.
    cmyk: Option<Rc<Space>>,
    converters: Converters,
    last_number: u64,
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

/// What a content stream can decide by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Allowed {
    All,
    /// Uncoloured patterns only have transparency (8.7.3.3, 11.6.7).
    NoColors,
    /// Glyph descriptions with `d1` are only shapes (Table 111).
    Shapes,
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
    /// The state at the beginning.
    initial: Rc<State>,
    allowed: Allowed,
    /// Where the items of the text object begin, if its glyphs do not show
    /// through each other.
    text_start: Option<usize>,
}

pub(crate) struct Interpreter<'d, 'a, 'c> {
    doc: &'d Document<'a>,
    layers: Option<Layers>,
    /// The profiles for device colours on this page.
    output: [Option<Rc<Space>>; 3],
    supplied: &'d [RenderFont],
    options: &'d RenderOptions,
    /// How often the page is turned clockwise.
    turns: i64,
    /// The spot colours that the page has, for proofs.
    inks: Vec<Ink>,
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
    /// How deep the glyphs of Type 3 fonts are nested.
    glyph_depth: usize,
    operations: usize,
    /// The items of the page, also of its groups and soft masks.
    items: usize,
    /// How much content was read.
    bytes: usize,
    /// Where colours are mixed at the moment.
    blending: Blending,
    /// The same for the groups around, from the outside.
    around: Vec<Blending>,
    /// Whether the group is a knockout group.
    in_knockout: bool,
    /// Whether the page has transparency (Annex Q).
    is_transparent: bool,
    patterns: HashMap<PatternKey, KnownPattern>,
    masks: HashMap<u64, KnownMask>,
    /// The spaces for the colours of uncoloured patterns, by the numbers of
    /// the Pattern spaces.
    under: HashMap<u64, Rc<Space>>,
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
    pub(crate) fn new(doc: &'d Document<'a>, options: &'d RenderOptions, turns: i64, cache: &'c mut Cache) -> Self {
        let mut last = std::mem::take(cache);
        cache.last_number = last.last_number;
        cache.converters = std::mem::take(&mut last.converters);
        cache.converters.begin();
        let mut out = Self {
            doc,
            layers: None,
            output: [const { None }; 3],
            supplied: &options.fonts,
            options,
            turns,
            inks: Vec::new(),
            last,
            cache,
            picture: Picture::new(Blending::srgb()),
            warnings: Vec::new(),
            fonts: BTreeMap::new(),
            images: BTreeMap::new(),
            image_bytes: 0,
            active: BTreeSet::new(),
            glyph_depth: 0,
            operations: 0,
            items: 0,
            bytes: 0,
            blending: Blending::srgb(),
            around: Vec::new(),
            in_knockout: false,
            is_transparent: false,
            patterns: HashMap::new(),
            masks: HashMap::new(),
            under: HashMap::new(),
        };
        match doc.layers() {
            Ok(layers) => out.layers = layers.map(|layers| out.states(layers)),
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
        let intents = self.output.clone();
        if let (None, Some(profile)) = (&self.output[2], cmyk) {
            self.output[2] = Some(self.profile_of_caller(profile));
        }
        let press = self.options.proof.then(|| self.press());
        if let Some(press) = &press {
            self.blending = press.clone();
        }
        let (stated, is_knockout) = self.page_group(page);
        // Most pages are like they were the last time.
        let mut is_transparent = self.last.is_transparent;
        let mut inks = Rc::clone(&self.last.inks);
        // Each time, at least one of them is right.
        for _ in 0..4 {
            let srgb = Blending::srgb();
            // Without transparency, colours are not mixed, and go directly to
            // the picture.
            let group = stated.as_ref().filter(|_| is_transparent);
            let blending = match &press {
                Some(press) => Blending { inks: Some(Rc::clone(&inks)), ..press.clone() },
                None if is_transparent => group.cloned().unwrap_or_else(|| self.blending_of_intents(&intents)),
                None => srgb.clone(),
            };
            self.picture = Picture::new(blending.clone());
            (self.blending, self.is_transparent) = (blending.clone(), false);
            (self.operations, self.items, self.bytes) = (0, 0, 0);
            self.inks.clear();
            let look = LIKE_PAGES;
            self.picture.converter = self.cache.converters.between(&blending, &srgb, look);
            let devices = self.devices(&page.resources);
            let black = self.colored(device_space(1), devices, vec![0.0], look);
            let mut state = State::new(ONE, black, look);
            // A press has its own colours, into which those of the page group
            // are converted at the end (11.4.7).
            if let Some(group) = group.filter(|group| group.number != blending.number) {
                let outer = state.clone();
                let mut is_transparent = false;
                self.group(&outer, None, (true, is_knockout, Some(group.clone())), |this| {
                    this.color_in_group(&mut state);
                    this.content(data, &page.resources, state, Allowed::All);
                    is_transparent = this.is_transparent;
                });
                // That there is this group does not count.
                self.is_transparent = is_transparent;
            } else {
                self.in_knockout = is_knockout;
                self.content(data, &page.resources, state, Allowed::All);
                if is_knockout && self.is_transparent {
                    self.join(0, true);
                }
                self.in_knockout = false;
            }
            if self.options.annotations {
                self.annotations(page);
            }
            let is_right = self.is_transparent == is_transparent;
            is_transparent = self.is_transparent;
            if press.is_none() {
                if is_right {
                    break;
                }
                continue;
            }
            let (used, is_too_long) = Inks::new(std::mem::take(&mut self.inks));
            if is_too_long {
                self.warn("11.7.3", "the page has too many spot colours, some are shown with process colours");
            }
            if used.is_like(&inks) && (is_right || stated.is_none()) {
                break;
            }
            inks = Rc::new(used);
        }
        self.cache.is_transparent = is_transparent;
        self.cache.inks = inks;
    }

    /// The states of layers for this purpose (8.11.4.4).
    fn states(&self, mut layers: Layers) -> Layers {
        let context = LayerContext { zoom: Some(self.options.zoom), ..LayerContext::default() };
        layers.apply_event(LayerEvent::View, &context);
        if self.options.purpose == Purpose::Print {
            layers.apply_event(LayerEvent::Print, &context);
        }
        for (layer, is_on) in &self.options.layers {
            layers.set(*layer, *is_on);
        }
        layers
    }

    /// The inks of the press for which a proof is.
    fn press(&mut self) -> Blending {
        let none = Devices::default();
        let space = self.output[2].clone();
        let known = space.as_ref().and_then(|space| self.cache.converters.blending(space, &none));
        if known.is_none() && space.is_some() {
            self.warn("14.11.5", "the profile of the press cannot be used for a proof, plain CMYK takes its place");
        }
        let blending = known.unwrap_or_else(|| Blending::of(&device_space(4)));
        Blending { is_native: true, ..blending }
    }

    fn content(&mut self, data: &[u8], resources: &Dictionary, state: State, allowed: Allowed) {
        self.bytes += data.len();
        let (operations, error) = parse_damaged_content(data);
        if let Some(error) = error {
            self.damaged(&error);
        }
        self.operations(&operations, resources, state, allowed);
    }

    fn operations(&mut self, operations: &[Operation], resources: &Dictionary, state: State, allowed: Allowed) {
        let visible = self.layers.as_ref().map(|l| l.visible_operations(self.doc, resources, operations)).transpose();
        let visible = visible.unwrap_or_else(|error| {
            self.damaged(&error);
            None
        });
        let mut run = self.run(resources, state, allowed);
        for (i, operation) in operations.iter().enumerate() {
            self.operations += 1;
            if self.operations > MAX_OPERATIONS || self.items > MAX_ITEMS {
                return self.warn("7.8.2", "the page has too many operations to be drawn completely");
            }
            let is_visible = visible.as_ref().is_none_or(|v| v.get(i).copied().unwrap_or(true));
            if let Err(error) = self.operation(&mut run, operation, is_visible) {
                self.damaged(&error);
            }
        }
        self.end_text(&mut run);
    }

    /// The beginning of a content stream.
    fn run<'r>(&mut self, resources: &'r Dictionary, state: State, allowed: Allowed) -> Run<'r> {
        let devices = self.devices(resources);
        Run {
            resources,
            initial: Rc::new(state.clone()),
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
            allowed,
            text_start: None,
        }
    }

    fn operation(&mut self, run: &mut Run<'_>, op: &Operation, visible: bool) -> Result<()> {
        let state = &mut run.state;
        match op.operator.as_slice() {
            // Only shapes matter (8.6.8).
            b"CS" | b"cs" | b"SC" | b"SCN" | b"sc" | b"scn" | b"G" | b"g" | b"RG" | b"rg" | b"K" | b"k" | b"ri"
            | b"sh"
                if run.allowed != Allowed::All => {}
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
                let mut color = self.colored(Rc::clone(&shared), devices, values, state.look);
                if matches!(space, ColorSpace::Pattern(_)) {
                    let object = self.resource(run.resources, "Pattern", name(op)?)?;
                    color.pattern = Some(Rc::new(PatternOf { object, initial: Rc::clone(&run.initial) }));
                }
                *color_of(&mut run.state, op) = color;
            }
            b"sh" if visible => self.shade(run, name(op)?)?,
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
        if run.allowed == Allowed::Shapes {
            return Ok(());
        }
        for (key, alpha) in ["ca", "CA"].into_iter().zip(&mut run.state.alpha) {
            if let Some(value) = self.entry(&dict, key)?.as_number() {
                *alpha = value.clamp(0.0, 1.0);
            }
        }
        if run.allowed == Allowed::All {
            self.set_look(&dict, &mut run.state.look)?;
            self.color_again(&mut run.state);
        }
        match self.entry(&dict, "BM")? {
            Object::Null => {}
            // The first one that is known (11.6.3).
            Object::Array(modes) => {
                let modes = modes.iter().map(|o| self.doc.file().resolve(o)).collect::<Result<Vec<_>>>()?;
                let known = modes.iter().filter_map(Object::as_name).find_map(|n| Mode::named(n.as_bytes()));
                run.state.mode = known.unwrap_or_default();
            }
            mode => {
                let known = mode.as_name().and_then(|n| Mode::named(n.as_bytes()));
                if known.is_none() {
                    self.warn("11.3.5", "a blend mode does not exist, Normal is used");
                }
                run.state.mode = known.unwrap_or_default();
            }
        }
        for (key, value) in [("AIS", &mut run.state.is_shape), ("TK", &mut run.state.text_knockout)] {
            // A text object has only one value (9.3.8).
            if let Object::Boolean(stated) = self.entry(&dict, key)?
                && !(key == "TK" && run.in_text)
            {
                *value = stated;
            }
        }
        match self.entry(&dict, "SMask")? {
            Object::Name(_) => run.state.mask = None,
            Object::Dictionary(mask) => run.state.mask = self.soft_mask(run, &mask)?,
            _ => {}
        }
        self.set_overprint(&dict, &mut run.state.overprint)?;
        if let Some(mode) = self.entry(&dict, "OPM")?.as_integer() {
            run.state.nonzero = mode == 1;
        }
        if run.state.overprint != [false; 2] && self.blending.inks.is_none() && !self.options.proof {
            self.warn("8.6.7", "only proofs show what overprints");
        }
        Ok(())
    }

    /// Whether filling and lines overprint (Table 57).
    fn set_overprint(&self, dict: &Dictionary, overprint: &mut [bool; 2]) -> Result<()> {
        let stroke = if let Object::Boolean(v) = self.entry(dict, "OP")? { Some(v) } else { None };
        let other = if let Object::Boolean(v) = self.entry(dict, "op")? { Some(v) } else { None };
        let [fill, line] = overprint;
        *fill = other.or(stroke).unwrap_or(*fill);
        *line = stroke.unwrap_or(*line);
        Ok(())
    }

    /// The parameters that decide how colours are converted.
    fn set_look(&self, dict: &Dictionary, look: &mut Look) -> Result<()> {
        if let Object::Name(intent) = self.entry(dict, "RI")? {
            look.intent = intent_of(intent.as_bytes());
        }
        if let Object::Name(compensation) = self.entry(dict, "UseBlackPtComp")? {
            // `Default` leaves it to the program (8.6.5.9).
            look.compensates = compensation != "OFF";
        }
        Ok(())
    }

    // Paths

    fn add(&mut self, state: &State, shape: Shape, matrix: Matrix, stroke: bool) {
        let color = if stroke { &state.stroke } else { &state.fill };
        let overprints = state.overprint[usize::from(stroke)] && self.blending.inks.is_some();
        let (paint, keeps) = match (&color.ink, &color.pattern) {
            (Some(ink), _) if overprints => {
                let values = state.nonzero.then_some(&*color.values);
                let keeps = self.converter(&color.space, &color.devices, state.look).unspecified(values);
                (Paint::Flat(Rc::clone(ink)), keeps)
            }
            (Some(ink), _) => (Paint::Flat(Rc::clone(ink)), 0),
            (None, Some(pattern)) => {
                let Some(known) = self.pattern(color, pattern, state, stroke) else { return };
                known
            }
            (None, None) => return,
        };
        self.push(state, shape, matrix, paint, stroke, keeps);
    }

    /// Adds an item with the transparency of the graphics state. `keeps` are
    /// the channels that it does not change (11.7.4.3).
    fn push(&mut self, state: &State, shape: Shape, matrix: Matrix, paint: Paint, stroke: bool, keeps: u32) {
        let opacity = state.alpha[usize::from(stroke)];
        if keeps != 0 && state.mode != Mode::Normal {
            // It overprints in a group, and the blend mode is for the group.
            let outer = State { alpha: [opacity; 2], ..state.clone() };
            let inner = outer.clone().without_transparency();
            return self.group(&outer, None, (false, false, None), |this| {
                this.push(&inner, shape, matrix, paint, stroke, keeps);
            });
        }
        let mut effect = self.effect(state);
        if keeps != 0 {
            self.picture.uses_backdrop = true;
            effect = Some(Rc::new(Effect { keeps, ..effect.as_deref().cloned().unwrap_or_default() }));
        }
        self.is_transparent |= opacity < 1.0;
        self.items += 1;
        self.picture.items.push(Item { shape, matrix, paint, opacity, clip: state.clip, effect });
    }

    fn effect(&mut self, state: &State) -> Option<Rc<Effect>> {
        let effect = Effect {
            mode: state.mode,
            mask: state.mask.clone(),
            is_shape: state.is_shape && (state.mask.is_some() || state.alpha != [1.0; 2]),
            keeps: 0,
        };
        self.picture.uses_backdrop |= effect.mode != Mode::Normal;
        if effect.mode == Mode::Normal && effect.mask.is_none() && !effect.is_shape {
            return None;
        }
        self.is_transparent = true;
        Some(Rc::new(effect))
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
            let area = rule.map(|rule| (Shape::Fill { path: Rc::clone(&path), rule }, matrix));
            let line = matches!(operator, b"S" | b"s" | b"B" | b"B*" | b"b" | b"b*").then(|| {
                let (style, adjusted) = (Rc::clone(&run.state.style), run.state.adjusted);
                (Shape::Stroke { path: Rc::clone(&path), style, adjusted }, matrix)
            });
            self.area_and_line(&run.state, area, line);
        }
        if let Some(rule) = clip {
            let area = vec![(path, run.state.ctm, rule)];
            self.clip(&mut run.state, area);
        }
    }

    /// Fills an area and draws its line. The line is not mixed with the area
    /// (11.7.4.4).
    fn area_and_line(&mut self, state: &State, area: Option<(Shape, Matrix)>, line: Option<(Shape, Matrix)>) {
        let is_both = area.is_some() && line.is_some();
        let add = |this: &mut Self, state: &State| {
            for (item, stroke) in [(&area, false), (&line, true)] {
                if let Some((shape, matrix)) = item {
                    this.add(state, shape.clone(), *matrix, stroke);
                }
            }
        };
        let overprints = self.blending.inks.is_some() && state.overprint == [true; 2];
        if is_both && state.is_transparent() && overprints && state.alpha[0] == state.alpha[1] {
            let inner = state.clone().without_transparency();
            return self.group(state, None, (false, false, None), |this| add(this, &inner));
        }
        let start = self.picture.items.len();
        add(self, state);
        // If only the line overprints, it does so over what was there before.
        let is_knockout = self.blending.inks.is_some() && state.overprint == [false, true];
        if is_both && (state.is_transparent() || is_knockout) {
            self.join(start, true);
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
        let masks = image.image.mask.as_ref().and_then(|mask| mask.image.fault.as_ref());
        for fault in image.image.fault.iter().chain(masks) {
            self.warn("8.9.5", format!("the data of an image are damaged: {fault}"));
        }
        if image.is_replaced {
            self.warn("8.6.5.5", "an image has an ICC profile that cannot be used");
        }
        let matrix = run.state.ctm;
        match &image.image.color_space {
            // Only shapes matter (8.6.8).
            Some(_) if run.allowed != Allowed::All => {}
            None => self.add(&run.state, Shape::Stencil(Rc::clone(image)), matrix, false),
            Some(space) => {
                let compensates = run.state.look.compensates;
                let look = Look { intent: image.intent.unwrap_or(run.state.look.intent), compensates };
                let converter = self.cache.converters.get(space, image.number, &run.devices, look, &self.blending);
                self.check(&converter);
                // Masks of images override the current one (11.6.4.3).
                let mut state = run.state.clone();
                if image.image.mask.is_some() || image.image.color_key.is_some() {
                    state.mask = None;
                }
                self.is_transparent |= image.image.mask.as_ref().is_some_and(|mask| mask.is_soft);
                self.note_inks(space, &run.devices);
                let overprints = state.overprint[0] && self.blending.inks.is_some();
                let keeps = if overprints { converter.unspecified(None) } else { 0 };
                let shape = Shape::Image(Rc::clone(image), converter);
                self.push(&state, shape, matrix, Paint::Flat(Rc::new([])), false, keeps);
            }
        }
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

fn color_of<'s>(state: &'s mut State, op: &Operation) -> &'s mut Color {
    if op.operator[0].is_ascii_uppercase() { &mut state.stroke } else { &mut state.fill }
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
