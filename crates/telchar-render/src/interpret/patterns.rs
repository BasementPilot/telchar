//! Patterns (ISO 32000-2 8.7) and the operator `sh`.

use super::*;
use crate::color::ConverterKey;
use crate::picture::Tiling;
use crate::shade::Shade;
use telchar_document::{DrawnShading, Geometry};

/// The pattern, the state at the beginning of its parent content stream, the
/// colour of an uncoloured pattern, and the space where colours are mixed.
pub(super) type PatternKey = (u64, *const State, Option<Vec<u32>>, u64);

/// A pattern that was read; `None` if it is damaged.
pub(super) struct KnownPattern {
    paint: Option<Paint>,
    /// Keeps what the key points to.
    _initial: Rc<State>,
}

/// A shading with the object that it was read from.
pub(super) struct KnownShading {
    object: Object,
    keys: Option<Vec<ObjectKey>>,
    drawn: DrawnShading,
    space: Rc<Space>,
    number: u64,
    /// With the colours for all conversions, for patterns and for `sh`.
    shades: RefCell<Vec<(ConverterKey, bool, Rc<Shade>)>>,
}

/// The colours of meshes in an Indexed space are converted before anything is
/// calculated (8.7.4.4).
fn expanded(mut drawn: DrawnShading) -> DrawnShading {
    let ColorSpace::Indexed { base, lookup } = &drawn.shading.color_space else { return drawn };
    let (base, lookup) = (ColorSpace::clone(base), lookup.clone());
    let ranges = base.ranges();
    let change = |color: &mut Vec<f64>| {
        let last = (lookup.len() / ranges.len().max(1)).saturating_sub(1);
        let index = color.first().map_or(0, |v| (v.max(0.0) + 0.5) as usize).min(last);
        let entry = lookup.iter().skip(index * ranges.len());
        *color = entry.zip(&ranges).map(|(&v, [low, high])| low + f64::from(v) / 255.0 * (high - low)).collect();
    };
    match &mut drawn.shading.geometry {
        Geometry::Triangles(vertices) | Geometry::Lattice { vertices, .. } => {
            vertices.iter_mut().for_each(|vertex| change(&mut vertex.color));
        }
        Geometry::Coons(patches) | Geometry::Tensor(patches) => {
            patches.iter_mut().flat_map(|patch| &mut patch.colors).for_each(change);
        }
        _ => {}
    }
    drawn.shading.background.iter_mut().for_each(change);
    drawn.shading.color_space = base;
    drawn
}

impl Interpreter<'_, '_, '_> {
    /// `sh` (8.7.4.2).
    pub(super) fn shade(&mut self, run: &Run<'_>, name: &[u8]) -> Result<()> {
        let object = self.resource(run.resources, "Shading", name)?;
        let known = self.shading(&object)?;
        let state = &run.state;
        let shade = self.colored_shade(&known, &run.devices, state.look, false);
        self.push(state, Shape::All, ONE, Paint::Shading(shade, state.ctm), false);
        Ok(())
    }

    /// A shading that is read only once, as long as it stays the same.
    fn shading(&mut self, object: &Object) -> Result<Rc<KnownShading>> {
        let mut ids = Vec::new();
        resources::references(object, &mut ids);
        let keys: Option<Vec<ObjectKey>> = ids.into_iter().map(|id| self.doc.file().object_key(id)).collect();
        let is_same = |known: &&Rc<KnownShading>| known.object == *object && known.keys == keys;
        // Without keys, it can only be the same on this page.
        if let Some(known) = self.cache.shadings.iter().find(is_same) {
            return Ok(Rc::clone(known));
        }
        let old = self.last.shadings.iter().find(is_same).filter(|_| keys.is_some()).cloned();
        let known = match old {
            Some(old) => old,
            None => {
                let drawn = expanded(self.doc.shading(object)?);
                let space = self.cache.space(drawn.shading.color_space.clone());
                let (object, number) = (object.clone(), self.cache.number());
                Rc::new(KnownShading { object, keys, drawn, space, number, shades: RefCell::default() })
            }
        };
        self.cache.shadings.push(Rc::clone(&known));
        Ok(known)
    }

    fn colored_shade(&mut self, known: &KnownShading, devices: &Devices, look: Look, is_pattern: bool) -> Rc<Shade> {
        let converter = self.converter(&known.space, devices, look);
        let mut shades = known.shades.borrow_mut();
        if let Some((.., shade)) = shades.iter().find(|(key, of, _)| *key == converter.key && *of == is_pattern) {
            return Rc::clone(shade);
        }
        let shade = Rc::new(Shade::new(&known.drawn, known.number, &converter, is_pattern));
        shades.push((converter.key, is_pattern, Rc::clone(&shade)));
        shade
    }

    /// What an area is painted with if the current colour is a pattern.
    pub(super) fn pattern(&mut self, color: &Color, pattern: &PatternOf, look: Look) -> Option<Paint> {
        let under = match &color.space.space {
            ColorSpace::Pattern(Some(base)) if base.components() == color.values.len() => {
                let space = match self.under.get(&color.space.number) {
                    Some(space) => Rc::clone(space),
                    None => {
                        let space = self.cache.space(ColorSpace::clone(base));
                        self.under.insert(color.space.number, Rc::clone(&space));
                        space
                    }
                };
                Some(self.colored(space, Rc::clone(&color.devices), color.values.to_vec(), look))
            }
            _ => None,
        };
        let ink = under.as_ref().and_then(|c| c.ink.as_ref()).map(|ink| ink.iter().map(|v| v.to_bits()).collect());
        let object = hash_of(|to| format!("{:?}", pattern.object).hash(to));
        let key = (object, Rc::as_ptr(&pattern.initial), ink, self.blending.number);
        if let Some(known) = self.patterns.get(&key) {
            return known.paint.clone();
        }
        let paint = self.new_pattern(color, pattern, under).unwrap_or_else(|error| {
            self.damaged(&error);
            None
        });
        // The tile can have transparency with which the pattern has to be
        // painted.
        if let Some(Paint::Tiling(tiling)) = &paint {
            self.picture.uses_backdrop |= tiling.picture.uses_backdrop;
        }
        let known = KnownPattern { paint: paint.clone(), _initial: Rc::clone(&pattern.initial) };
        self.patterns.insert(key, known);
        paint
    }

    fn new_pattern(&mut self, color: &Color, pattern: &PatternOf, under: Option<Color>) -> Result<Option<Paint>> {
        let body = match &pattern.object {
            Object::Reference(id) => self.doc.file().get(*id)?,
            other => Some(other.clone().into()),
        };
        let initial = &pattern.initial;
        let (dict, stream) = match &body {
            Some(IndirectBody::Stream(stream)) => (&stream.dict, Some(stream)),
            Some(IndirectBody::Object(Object::Dictionary(dict))) => (dict, None),
            _ => return Err(bad("a pattern shall be a dictionary or a stream (8.7.2)")),
        };
        let matrix = match self.numbers(dict, "Matrix")?.as_slice() {
            &[a, b, c, d, e, f] => Matrix { a, b, c, d, e, f }.then(&initial.ctm),
            _ => initial.ctm,
        };
        match (self.entry(dict, "PatternType")?.as_integer(), stream, pattern.object.as_reference()) {
            (Some(1), Some(stream), Some(id)) => self.tiling(stream, id, matrix, initial, under),
            (Some(2), ..) => {
                let shading = dict.get("Shading").ok_or_else(|| bad("a pattern needs a shading (Table 75)"))?;
                let known = self.shading(shading)?;
                let mut look = initial.look;
                if let Object::Dictionary(parameters) = self.entry(dict, "ExtGState")? {
                    self.set_look(&parameters, &mut look)?;
                }
                let shade = self.colored_shade(&known, &color.devices, look, true);
                Ok(Some(Paint::Shading(shade, matrix)))
            }
            _ => Err(bad("a pattern shall be a tiling pattern or a shading pattern (8.7.2)")),
        }
    }

    /// 8.7.3
    fn tiling(
        &mut self,
        stream: &Stream,
        id: ObjectId,
        matrix: Matrix,
        initial: &State,
        under: Option<Color>,
    ) -> Result<Option<Paint>> {
        let dict = &stream.dict;
        let &[a, b, c, d] = self.numbers(dict, "BBox")?.as_slice() else {
            return Err(bad("a tiling pattern needs a BBox (Table 74)"));
        };
        let bbox = Rect::new(a, b, c, d);
        let mut steps = [0.0; 2];
        for (step, key) in steps.iter_mut().zip(["XStep", "YStep"]) {
            let value = self.entry(dict, key)?.as_number().map(f64::abs);
            let value = value.filter(|v| *v > 0.0 && v.is_finite());
            *step = value.ok_or_else(|| bad(format!("{key} of a pattern shall be a number, but not 0 (Table 74)")))?;
        }
        let is_uncolored = self.entry(dict, "PaintType")?.as_integer() == Some(2);
        if is_uncolored && under.is_none() {
            return Err(bad("an uncoloured pattern needs a colour (8.7.3.3)"));
        }
        if self.active.len() >= MAX_DEPTH || self.active.contains(&id) {
            return Err(Error::new(ErrorKind::LimitExceeded, "patterns contain themselves or are nested too deeply"));
        }
        let Object::Dictionary(resources) = self.entry(dict, "Resources")? else {
            return Err(bad("a tiling pattern needs resources (Table 74)"));
        };
        let data = self.doc.stream_data(stream)?;

        let picture = std::mem::replace(&mut self.picture, Picture::new(self.blending.clone()));
        let was_knockout = std::mem::replace(&mut self.in_knockout, false);
        let mut state = initial.clone().without_transparency();
        (state.ctm, state.clip) = (ONE, None);
        self.color_in_group(&mut state);
        let mut allowed = Allowed::All;
        if let Some(under) = under.filter(|_| is_uncolored) {
            (state.fill, state.stroke) = (under.clone(), under);
            allowed = Allowed::NoColors;
        }
        self.clip(&mut state, vec![(Path::rect(&bbox).shared(), ONE, Rule::NonZero)]);
        self.active.insert(id);
        self.content(&data, &resources, state, allowed);
        self.active.remove(&id);
        self.in_knockout = was_knockout;
        let tile = std::mem::replace(&mut self.picture, picture);
        if tile.items.is_empty() {
            return Ok(None);
        }
        Ok(Some(Paint::Tiling(Rc::new(Tiling { picture: tile, matrix, bbox, steps, hash: 0 }.hashed()))))
    }
}
