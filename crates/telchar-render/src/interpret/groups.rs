//! Form XObjects (ISO 32000-2 8.10), transparency groups (11.6.6) and soft
//! masks (11.6.5.1).

use super::*;

/// The steps of a transfer function.
const STEPS: usize = 1024;

/// What a group attributes dictionary says.
#[derive(Debug, Default)]
struct Attributes {
    isolated: bool,
    knockout: bool,
    space: Option<Object>,
}

/// A form XObject before its content is carried out.
struct Form {
    state: State,
    /// The clipping path that begins the form, if it has a `BBox`.
    root: Option<usize>,
    resources: Dictionary,
    data: Vec<u8>,
}

impl Interpreter<'_, '_, '_> {
    /// The space that the group of the page states, and whether it is a
    /// knockout group (11.4.7).
    pub(super) fn page_group(&mut self, page: &PageInfo) -> (Option<Blending>, bool) {
        let attributes = self.attributes(&page.dict).unwrap_or_else(|error| {
            self.damaged(&error);
            None
        });
        let attributes = attributes.unwrap_or_default();
        let blending = attributes.space.as_ref().and_then(|space| {
            let devices = self.devices(&page.resources);
            Some(self.group_space(space, &devices)?.1)
        });
        (blending, attributes.knockout)
    }

    /// The space where the colours of other pages are mixed: that of the
    /// output intents, or else sRGB.
    pub(super) fn blending_of_intents(&mut self, intents: &[Option<Rc<Space>>; 3]) -> Blending {
        let none = Devices::default();
        let intent = [2, 1].into_iter().find_map(|i| self.cache.converters.blending(intents[i].as_ref()?, &none));
        intent.unwrap_or_else(Blending::srgb)
    }

    /// `None` if it is no transparency group.
    fn attributes(&self, dict: &Dictionary) -> Result<Option<Attributes>> {
        let Object::Dictionary(group) = self.entry(dict, "Group")? else { return Ok(None) };
        if self.entry(&group, "S")? != Object::name("Transparency") {
            return Ok(None);
        }
        let is = |key: &str| Result::Ok(self.entry(&group, key)? == Object::Boolean(true));
        let space = group.get("CS").cloned().filter(|space| *space != Object::Null);
        Ok(Some(Attributes { isolated: is("I")?, knockout: is("K")?, space }))
    }

    /// The colour space of a group, and what stands for it. `None` with a
    /// warning if colours cannot be mixed there.
    fn group_space(&mut self, object: &Object, devices: &Devices) -> Option<(Rc<Space>, Blending)> {
        let resolved = self.doc.file().resolve(object).unwrap_or(Object::Null);
        let index = match resolved.as_name().map(telchar_syntax::Name::as_bytes) {
            Some(b"DeviceGray") => Some(0),
            Some(b"DeviceRGB") => Some(1),
            Some(b"DeviceCMYK") => Some(2),
            _ => None,
        };
        let space = match index {
            Some(i) => devices.defaults[i].clone().unwrap_or_else(|| device_space([1, 3, 4][i])),
            None => match self.space(object) {
                Ok(space) => space,
                Err(error) => {
                    self.damaged(&error);
                    return None;
                }
            },
        };
        // A device space is that of the group around, if it has as many
        // components and says what the colours are (11.6.6).
        if space.space.is_device() {
            let count = space.space.components();
            let groups = self.around.iter().chain([&self.blending]).rev();
            let mut same = groups.filter(|b| b.process == count && !b.space.space.is_device());
            if let Some(same) = same.next() {
                return Some((space, same.clone()));
            }
        }
        let mut blending = self.cache.converters.blending(&space, devices);
        if let Some(blending) = &mut blending {
            // The same space as that of a group around has the same inks.
            let is_same = |b: &&Blending| b.number == blending.number || b.space.space == blending.space.space;
            if let Some(same) = self.around.iter().chain([&self.blending]).rev().find(is_same) {
                *blending = same.clone();
            }
        }
        if blending.is_none() {
            self.warn("11.3.4", "colours cannot be mixed in the colour space of a group, another one is used");
        }
        blending.map(|blending| (space, blending))
    }

    fn open_form(&mut self, run: &Run<'_>, form: &Stream, mut state: State) -> Result<Form> {
        if self.bytes > MAX_BYTES {
            return Err(Error::new(ErrorKind::LimitExceeded, "the page has too much content together"));
        }
        if let &[a, b, c, d, e, f] = self.numbers(&form.dict, "Matrix")?.as_slice() {
            state.ctm = Matrix { a, b, c, d, e, f }.then(&state.ctm);
        }
        // Old files let forms use the resources of the page.
        let resources = match self.entry(&form.dict, "Resources")? {
            Object::Dictionary(own) => own,
            _ => run.resources.clone(),
        };
        let (data, error) = self.doc.damaged_stream_data(form);
        if let Some(error) = error {
            self.damaged(&error);
        }
        let mut root = None;
        if let &[a, b, c, d] = self.numbers(&form.dict, "BBox")?.as_slice() {
            let area = vec![(Path::rect(&Rect::new(a, b, c, d)).shared(), state.ctm, Rule::NonZero)];
            self.clip(&mut state, area);
            root = state.clip;
        }
        Ok(Form { state, root, resources, data })
    }

    pub(super) fn form(&mut self, run: &Run<'_>, id: ObjectId, form: &Stream) -> Result<()> {
        if self.active.len() >= MAX_DEPTH {
            return Err(Error::new(ErrorKind::LimitExceeded, "form XObjects are nested too deeply"));
        }
        if self.active.contains(&id) {
            return Err(bad(format!("the form XObject {id} contains itself (8.10.1)")));
        }
        let attributes = self.attributes(&form.dict)?;
        let mut opened = self.open_form(run, form, run.state.clone())?;
        self.active.insert(id);
        let allowed = run.allowed;
        if let Some(attributes) = attributes {
            opened.state = opened.state.without_transparency();
            // Only isolated groups have their own colour space.
            let space = attributes.space.as_ref().filter(|_| attributes.isolated);
            let space = space.and_then(|space| {
                let devices = self.devices(&opened.resources);
                self.group_space(space, &devices)
            });
            let kind = (attributes.isolated, attributes.knockout, space.map(|(_, blending)| blending));
            let Form { mut state, root, resources, data } = opened;
            self.group(&run.state, root, kind, |this| {
                this.color_in_group(&mut state);
                this.content(&data, &resources, state, allowed);
            });
        } else {
            self.content(&opened.data, &opened.resources, opened.state, allowed);
        }
        self.active.remove(&id);
        Ok(())
    }

    /// Paints what `content` adds as one object with the transparency of
    /// `state`. `kind` is whether the group is isolated, whether it is a
    /// knockout group, and its space. `root` is the clipping path that all
    /// items have; without it, they have that of `state`.
    pub(super) fn group(
        &mut self,
        state: &State,
        root: Option<usize>,
        (isolated, knockout, blending): (bool, bool, Option<Blending>),
        content: impl FnOnce(&mut Self),
    ) {
        if let Some(root) = root {
            self.picture.clips[root].outer = None;
        }
        let before = std::mem::take(&mut self.picture.items);
        let used_backdrop = std::mem::take(&mut self.picture.uses_backdrop);
        let was_knockout = std::mem::replace(&mut self.in_knockout, knockout);
        let parent = blending.filter(|b| b.number != self.blending.number).map(|b| {
            // Spot colours go through all groups (11.7.3).
            let b = Blending { inks: self.blending.inks.clone(), ..b };
            let parent = std::mem::replace(&mut self.blending, b);
            self.around.push(parent.clone());
            parent
        });
        content(self);
        let own = self.blending.clone();
        let converter = parent.and_then(|parent| {
            self.around.pop();
            self.blending = parent;
            self.cache.converters.between(&own, &self.blending, state.look)
        });
        self.in_knockout = was_knockout;
        let mut items = std::mem::replace(&mut self.picture.items, before);
        let sees_backdrop = self.picture.uses_backdrop && !isolated;
        let hides_backdrop = self.picture.uses_backdrop && isolated;
        self.picture.uses_backdrop = used_backdrop || sees_backdrop;
        if items.is_empty() {
            return;
        }
        let is_same = converter.is_none() && !hides_backdrop;
        if is_same && !knockout && !self.in_knockout && !state.is_transparent() {
            // It makes no difference that it is a group.
            if let Some(root) = root {
                self.picture.clips[root].outer = state.clip;
            }
            self.picture.items.append(&mut items);
            return;
        }
        let opacity = state.alpha[0];
        let effect = self.effect(state);
        self.is_transparent |= opacity < 1.0;
        if let ([item], true) = (items.as_mut_slice(), is_same)
            && item.opacity >= 1.0
            && item.effect.is_none()
        {
            if let Some(root) = root {
                self.picture.clips[root].outer = state.clip;
            }
            (item.opacity, item.effect) = (opacity, effect);
            self.picture.items.append(&mut items);
            return;
        }
        self.is_transparent = true;
        let group = Group { items, isolated, knockout, blending: own, converter };
        let clip = state.clip.filter(|_| root.is_some());
        self.picture.items.push(of_group(group, opacity, clip, effect));
    }

    /// Makes the last items one object that is painted without transparency
    /// of its own.
    pub(super) fn join(&mut self, start: usize, knockout: bool) {
        if self.picture.items.len() < start + 2 {
            return;
        }
        let items = self.picture.items.split_off(start);
        let group = Group { items, isolated: false, knockout, blending: self.blending.clone(), converter: None };
        self.picture.items.push(of_group(group, 1.0, None, None));
    }

    // Soft masks

    /// `None` if there is nothing that could be a mask.
    pub(super) fn soft_mask(&mut self, run: &Run<'_>, mask: &Dictionary) -> Result<Option<Rc<SoftMask>>> {
        let state = &run.state;
        let key = hash_of(|to| {
            format!("{mask:?}").hash(to);
            state.ctm.to_array().map(f64::to_bits).hash(to);
            (
                state.look,
                self.blending.key(),
                state.overprint,
                state.nonzero,
                state.text_knockout,
                state.is_shape,
                state.adjusted,
            )
                .hash(to);
            format!("{:?}", state.style).hash(to);
            for color in [&state.fill, &state.stroke] {
                (color.space.number, Rc::as_ptr(&color.devices)).hash(to);
                color.values.iter().for_each(|v| v.to_bits().hash(to));
                color.pattern.as_ref().map(Rc::as_ptr).hash(to);
            }
        });
        if let Some(known) = self.masks.get(&key) {
            return Ok(known.mask.clone());
        }
        self.operations += OPERATIONS_OF_MASK;
        // Damaged masks give only one warning.
        let state = run.state.clone();
        self.masks.insert(key, KnownMask { mask: None, _state: state.clone() });
        let made = self.new_soft_mask(run, mask, state)?;
        if let Some(known) = self.masks.get_mut(&key) {
            known.mask = Some(Rc::clone(&made));
        }
        Ok(Some(made))
    }

    fn new_soft_mask(&mut self, run: &Run<'_>, mask: &Dictionary, state: State) -> Result<Rc<SoftMask>> {
        let is_luminosity = match self.entry(mask, "S")?.as_name().map(telchar_syntax::Name::as_bytes) {
            Some(b"Luminosity") => true,
            Some(b"Alpha") => false,
            _ => return Err(bad("a soft mask shall be Alpha or Luminosity (Table 142)")),
        };
        let id = mask.get_reference("G").ok_or_else(|| bad("a soft mask needs a group (Table 142)"))?;
        let Some(IndirectBody::Stream(form)) = self.doc.file().get(id)? else {
            return Err(bad("the group of a soft mask shall be a form XObject (Table 142)"));
        };
        if self.active.len() >= MAX_DEPTH || self.active.contains(&id) {
            return Err(Error::new(ErrorKind::LimitExceeded, "soft masks contain themselves or are nested too deeply"));
        }
        let transfer = match self.entry(mask, "TR")? {
            Object::Null | Object::Name(_) => None,
            _ => {
                let function = self.doc.function(mask.get("TR").unwrap_or(&Object::Null))?;
                let value = |i: usize| {
                    let out = function.eval_near(&[i as f64 / STEPS as f64])?;
                    Ok(out.first().copied().unwrap_or(0.0).clamp(0.0, 1.0) as f32)
                };
                Some((0..=STEPS).map(value).collect::<Result<Vec<_>>>()?)
            }
        };
        let attributes = self.attributes(&form.dict)?.unwrap_or_default();
        let devices = match self.entry(&form.dict, "Resources")? {
            Object::Dictionary(own) => self.devices(&own),
            _ => Rc::clone(&run.devices),
        };
        let space = attributes.space.as_ref().filter(|_| is_luminosity);
        let space = space.and_then(|space| self.group_space(space, &devices));
        let (space, blending) = match space {
            Some((space, blending)) => (Some(space), blending),
            None => (None, self.blending.clone()),
        };
        // Spot colours are not available there (11.7.3).
        let blending = Blending { inks: None, ..blending };

        let picture = std::mem::replace(&mut self.picture, Picture::new(blending.clone()));
        let parent = std::mem::replace(&mut self.blending, blending);
        self.around.push(parent);
        let was_knockout = std::mem::replace(&mut self.in_knockout, attributes.knockout);
        let mut state = state.without_transparency();
        state.clip = None;
        let opened = self.open_form(run, &form, state);
        let colors = is_luminosity.then(|| self.mask_colors(mask, space.as_ref(), &devices));
        let content = opened.map(|opened| {
            self.active.insert(id);
            let Form { mut state, resources, data, .. } = opened;
            self.color_in_group(&mut state);
            self.content(&data, &resources, state, run.allowed);
            self.active.remove(&id);
        });
        self.in_knockout = was_knockout;
        let own = self.blending.clone();
        if let Some(parent) = self.around.pop() {
            self.blending = parent;
        }
        let mut made = std::mem::replace(&mut self.picture, picture);
        content?;
        let is_isolated = attributes.isolated && made.uses_backdrop;
        if attributes.knockout || is_isolated {
            let items = std::mem::take(&mut made.items);
            let Attributes { isolated, knockout, .. } = attributes;
            let group = Group { items, isolated, knockout, blending: own, converter: None };
            made.items.push(of_group(group, 1.0, None, None));
        }
        let (backdrop, luminosity) = colors.unwrap_or_default();
        Ok(Rc::new(SoftMask { picture: made, backdrop, luminosity, transfer, hash: 0 }.hashed()))
    }

    /// The colour of the backdrop, and how to calculate the luminosity in a
    /// CIE-based space.
    fn mask_colors(
        &mut self,
        mask: &Dictionary,
        space: Option<&Rc<Space>>,
        devices: &Rc<Devices>,
    ) -> (Option<Rc<[f32]>>, Option<Rc<Converter>>) {
        let look = Look { intent: RenderingIntent::RelativeColorimetric, compensates: true };
        let Some(space) = space else {
            // Without a space, which is an error, the backdrop is black.
            let converter = self.converter(&device_space(1), devices, look);
            return (Some(converter.ink(&[0.0])), None);
        };
        let values = self.numbers(mask, "BC").unwrap_or_default();
        let is_right = values.len() == space.space.components();
        let values = if is_right { values } else { color::initial(&space.space) };
        let backdrop = self.converter(space, devices, look).ink(&values);
        let light = (!space.space.is_device()).then(|| {
            let none = Devices::default();
            self.cache.converters.get(&space.space, space.number, &none, look, &Blending::srgb())
        });
        (Some(backdrop), light)
    }
}

fn of_group(group: Group, opacity: f64, clip: Option<usize>, effect: Option<Rc<Effect>>) -> Item {
    let paint = Paint::Flat(Rc::new([]));
    Item { shape: Shape::Group(Rc::new(group)), matrix: ONE, paint, opacity, clip, effect }
}

/// A soft mask that was read.
pub(super) struct KnownMask {
    mask: Option<Rc<SoftMask>>,
    /// Keeps what the key points to.
    _state: State,
}
