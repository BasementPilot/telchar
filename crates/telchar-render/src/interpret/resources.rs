//! Colour spaces, fonts and images of content streams, which are read only
//! once as long as they stay the same.

use super::*;

/// A font with the outlines that were necessary so far.
#[derive(Debug)]
pub(super) struct LoadedFont {
    pub(super) font: Arc<DrawnFont>,
    /// `None` if a glyph is damaged.
    pub(super) outlines: RefCell<HashMap<u16, Option<Rc<SharedPath>>>>,
    /// The glyph descriptions of Type 3 fonts.
    pub(super) operations: RefCell<HashMap<u8, Rc<Vec<Operation>>>>,
    /// The font of the caller that takes the place of one that is not
    /// embedded.
    pub(super) substitute: Option<usize>,
}

/// How to recognize a font.
pub(super) enum FontKey {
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

/// A colour space with the object that it was read from.
pub(super) struct KnownSpace {
    pub(super) object: Object,
    /// Of all objects that this one refers to.
    pub(super) keys: Vec<ObjectKey>,
    pub(super) space: Rc<Space>,
}

/// An image with what its dictionary says about its colours.
pub(super) struct Decoded {
    pub(super) image: DecodedImage,
    pub(super) intent: Option<RenderingIntent>,
    pub(super) is_replaced: bool,
}

impl Interpreter<'_, '_, '_> {
    pub(super) fn color_space(&mut self, run: &mut Run<'_>, name: &[u8]) -> Result<Rc<Space>> {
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
    pub(super) fn space(&mut self, object: &Object) -> Result<Rc<Space>> {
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
    pub(super) fn in_place_of_profile(&self, object: &Object) -> Option<ColorSpace> {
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
    pub(super) fn devices(&mut self, resources: &Dictionary) -> Rc<Devices> {
        let mut out = Devices { output: self.meanings(), ..Devices::default() };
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

    /// What device colours mean without default spaces: those of the nearest
    /// group around with as many components (11.7.2), or of the device.
    fn meanings(&self) -> [Option<Rc<Space>>; 3] {
        let mut out = self.output.clone();
        for blending in self.around.iter().chain([&self.blending]).filter(|b| !b.space.space.is_device()) {
            if let Some(i) = [1, 3, 4].iter().position(|&count| count == blending.process) {
                out[i] = Some(Rc::clone(&blending.space));
            }
        }
        out
    }

    /// The first profile for each kind of device (14.11.5). The standard
    /// leaves the choice to the program.
    pub(super) fn output_intents(&mut self, page: &PageInfo) -> Result<()> {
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

    pub(super) fn profile_of_caller(&mut self, profile: &IccProfile) -> Rc<Space> {
        let is_same = |known: &Rc<Space>| match &known.space {
            ColorSpace::IccBased(known) => std::ptr::eq(known.data(), profile.data()),
            _ => false,
        };
        let known = self.last.cmyk.take().filter(is_same);
        let space = known.unwrap_or_else(|| self.cache.space(ColorSpace::IccBased(profile.clone())));
        self.cache.cmyk = Some(Rc::clone(&space));
        space
    }

    pub(super) fn colored(&mut self, space: Rc<Space>, devices: Rc<Devices>, values: Vec<f64>, look: Look) -> Color {
        let ink = self.ink(&space, &devices, &values, look);
        Color { space, devices, values: values.into(), ink, pattern: None }
    }

    /// Converts the current colours again after a parameter has changed.
    pub(super) fn color_again(&mut self, state: &mut State) {
        for color in [&mut state.fill, &mut state.stroke] {
            color.ink = self.ink(&color.space, &color.devices, &color.values, state.look);
        }
    }

    /// The current colours in a group with another space.
    pub(super) fn color_in_group(&mut self, state: &mut State) {
        for color in [&mut state.fill, &mut state.stroke] {
            let defaults = color.devices.defaults.clone();
            color.devices = Rc::new(Devices { defaults, output: self.meanings() });
        }
        self.color_again(state);
    }

    pub(super) fn ink(&mut self, space: &Space, devices: &Devices, values: &[f64], look: Look) -> Option<Rc<[f32]>> {
        match &space.space {
            ColorSpace::Pattern(_) => return None,
            ColorSpace::Separation { name, .. } if *name == "None" => return None,
            ColorSpace::DeviceN(n) if n.names.iter().all(|name| *name == "None") => return None,
            _ => {}
        }
        let converter = self.converter(space, devices, look);
        Some(converter.ink(values))
    }

    /// From a colour space to the one where colours are mixed.
    pub(super) fn converter(&mut self, space: &Space, devices: &Devices, look: Look) -> Rc<Converter> {
        let converter = self.cache.converters.get(&space.space, space.number, devices, look, &self.blending);
        self.check(&converter);
        self.note_inks(&space.space, devices);
        converter
    }

    /// Notes the spot colours of a space for proofs.
    pub(super) fn note_inks(&mut self, space: &ColorSpace, devices: &Devices) {
        if self.blending.inks.is_some() {
            self.cache.converters.inks(space, devices, &mut self.inks);
        }
    }

    pub(super) fn check(&mut self, converter: &Converter) {
        if !converter.is_exact {
            self.warn("8.6.5.5", "an ICC profile is damaged, its alternate colour space is used");
        }
    }

    pub(super) fn decoded(&self, stream: &Stream) -> Result<Decoded> {
        let image = self.doc.decoded_image(stream)?;
        let intent = self.entry(&stream.dict, "Intent")?;
        let space = self.entry(&stream.dict, "ColorSpace")?;
        // Device spaces are names, and not arrays.
        let is_replaced = space.as_array().is_some() && image.color_space.as_ref().is_some_and(ColorSpace::is_device);
        Ok(Decoded { image, intent: intent.as_name().map(|n| intent_of(n.as_bytes())), is_replaced })
    }

    /// The font of a resource; `None` if it is damaged.
    pub(super) fn font(&mut self, object: &Object) -> Result<Option<Rc<LoadedFont>>> {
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
                    None => match id {
                        Some(id) => self.doc.drawn_font(id)?,
                        None => Arc::new(DrawnFont::read(self.doc, &self.dictionary(object)?)?),
                    },
                };
                let substitute = if font.is_embedded() || font.is_type3() { None } else { self.substitute(&font) };
                Rc::new(LoadedFont { font, outlines: RefCell::default(), operations: RefCell::default(), substitute })
            }
        };
        if !font.font.is_type3() && !font.font.is_embedded() {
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
    pub(super) fn substitute(&self, font: &DrawnFont) -> Option<usize> {
        let is_named = |f: &RenderFont| f.name.as_ref().is_some_and(|n| n.eq_ignore_ascii_case(font.name()));
        let named = self.supplied.iter().position(is_named);
        named.or_else(|| self.supplied.iter().position(|f| f.name.is_none()))
    }
}

/// Whether a space can be the default for a device space (8.6.5.6).
fn is_default(space: &ColorSpace, components: usize) -> bool {
    let is_other = space.is_lab() || matches!(space, ColorSpace::Indexed { .. } | ColorSpace::Pattern(_));
    !is_other && space.components() == components
}

pub(super) fn references(object: &Object, out: &mut Vec<ObjectId>) {
    match object {
        Object::Reference(id) => out.push(*id),
        Object::Array(items) => items.iter().for_each(|o| references(o, out)),
        Object::Dictionary(d) => d.iter().for_each(|(_, o)| references(o, out)),
        _ => {}
    }
}
