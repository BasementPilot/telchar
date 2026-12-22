//! Colours as sRGB (ISO 32000-2 8.6, 10.3). A colour space becomes a
//! [`Converter`] once, with everything else that colours depend on: the
//! rendering intent, black point compensation, the default colour spaces, the
//! output intent, and the space in which colours are mixed. Where none of them says what a device colour means, it
//! is converted as 10.4.2 states.

use crate::changes::hash_of;
use crate::layer::MAX_CHANNELS;
use std::collections::HashMap;
use std::hash::Hash;
use std::rc::Rc;
use std::sync::OnceLock;
use telchar_document::coverage::blend::luminosity;
use telchar_document::icc_transform::{
    D50, Fast, Grid, Matrix3, Reverse, Transform, Xyz, apply, srgb_of, xyz_of_lab, xyz_of_srgb,
};
use telchar_document::{ColorSpace, DecodedImage, Function, IccColorSpace, IccProfile, RenderingIntent};
use telchar_images::read_sample;
use telchar_syntax::Name;

/// Bytes of 0 and 255 are 0 and 1.
pub(crate) fn part(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// A colour space with a number that no other one has.
#[derive(Debug)]
pub(crate) struct Space {
    pub(crate) space: ColorSpace,
    pub(crate) number: u64,
}

/// What device colours mean. The order is gray, RGB, CMYK.
#[derive(Debug, Default)]
pub(crate) struct Devices {
    /// The default colour spaces of the resources (8.6.5.6).
    pub(crate) defaults: [Option<Rc<Space>>; 3],
    /// The profiles of the output intents (14.11.5), or of the caller.
    pub(crate) output: [Option<Rc<Space>>; 3],
}

/// What a conversion depends on besides the colour space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Look {
    pub(crate) intent: RenderingIntent,
    /// Black point compensation (8.6.5.9).
    pub(crate) compensates: bool,
}

/// The number of a space, and what else its colours depend on.
pub(crate) type ConverterKey = (u64, Look, [u64; 6], [u64; 2]);

/// The number of sRGB as the space where colours are mixed, which is also
/// DeviceRGB if nothing says what that is.
const SRGB: u64 = 3;

/// A spot colour of a proof.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Ink {
    pub(crate) name: Vec<u8>,
    /// The light that a tint from 0 to 1 leaves of white paper, as parts of
    /// X, Y and Z.
    light: Rc<[[f32; 3]; INK_STEPS + 1]>,
}

/// The steps of the tints of spot colours.
const INK_STEPS: usize = 255;

impl Ink {
    /// `additive` is 1 minus the tint.
    pub(crate) fn light(&self, additive: f32) -> [f32; 3] {
        let at = (1.0 - additive.clamp(0.0, 1.0)) * INK_STEPS as f32;
        let (a, b) = (self.light[at as usize], self.light[(at as usize + 1).min(INK_STEPS)]);
        [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * at.fract())
    }
}

/// The spot colours of a proof. Each has a channel of its own behind those of
/// the process colour, also inside of groups (11.7.3).
#[derive(Debug, Default)]
pub(crate) struct Inks {
    pub(crate) list: Vec<Ink>,
    /// Others have another number.
    hash: u64,
}

/// The most spot colours.
const MOST_INKS: usize = MAX_CHANNELS - 4;

impl Inks {
    /// The second value is whether some of them have no channel.
    pub(crate) fn new(mut list: Vec<Ink>) -> (Self, bool) {
        let is_too_long = list.len() > MOST_INKS;
        list.truncate(MOST_INKS);
        let hash = hash_of(|to| {
            for ink in &list {
                ink.name.hash(to);
                ink.light.iter().flatten().for_each(|v| v.to_bits().hash(to));
            }
        });
        (Self { hash: if list.is_empty() { 0 } else { hash }, list }, is_too_long)
    }

    pub(crate) fn is_like(&self, other: &Self) -> bool {
        self.hash == other.hash
    }
}

/// The space where the colours of a page or group are mixed (11.3.4).
#[derive(Debug, Clone)]
pub(crate) struct Blending {
    /// A device space stands for itself only if nothing says what it means.
    pub(crate) space: Rc<Space>,
    /// The channels of the process colour.
    pub(crate) process: usize,
    /// Other spaces have other numbers.
    pub(crate) number: u64,
    /// The spot colours of a proof, and nothing in other pictures.
    pub(crate) inks: Option<Rc<Inks>>,
    /// Whether the process colours are the inks of the press.
    pub(crate) is_native: bool,
}

impl Blending {
    pub(crate) fn srgb() -> Self {
        let space = Rc::new(Space { space: ColorSpace::DeviceRgb, number: SRGB });
        Self { space, process: 3, number: SRGB, inks: None, is_native: false }
    }

    pub(crate) fn of(space: &Rc<Space>) -> Self {
        let (space, process, number) = (Rc::clone(space), space.space.components(), space.number);
        Self { space, process, number, inks: None, is_native: false }
    }

    /// How many spot colours there are.
    pub(crate) fn spots(&self) -> usize {
        self.inks.as_ref().map_or(0, |inks| inks.list.len())
    }

    /// The names of the inks, if it is a press.
    pub(crate) fn names(&self) -> Vec<Vec<u8>> {
        let process = ["Cyan", "Magenta", "Yellow", "Black"].into_iter().take(self.process);
        let spots = self.inks.iter().flat_map(|inks| &inks.list).map(|ink| ink.name.clone());
        process.map(|name| name.as_bytes().to_vec()).chain(spots).collect()
    }

    /// Stands for everything that decides what the channels are.
    pub(crate) fn key(&self) -> [u64; 2] {
        [self.number, self.inks.as_ref().map_or(0, |inks| inks.hash | 1)]
    }

    /// The channels of colourants, which have no channel if nothing is
    /// painted with them. `None` if one of them is not available, so that the
    /// alternate space is used (11.7.3).
    fn channels_of(&self, names: &[Name], process: Option<&(ColorSpace, Vec<Name>)>) -> Option<Vec<Option<usize>>> {
        let inks = self.inks.as_ref()?;
        let channel = |name: &Name| {
            if *name == "None" {
                return Some(None);
            }
            if let Some(index) = process_colorant(name, process) {
                return index.filter(|_| self.is_native && self.process == 4).map(Some);
            }
            let spot = inks.list.iter().position(|ink| ink.name == name.as_bytes())?;
            Some(Some(self.process + spot))
        };
        names.iter().map(channel).collect()
    }

    /// Whether the colours are those of the picture.
    pub(crate) fn is_srgb(&self) -> bool {
        self.number == SRGB
    }

    /// The luminosity of a colour in a device space (11.5.3).
    pub(crate) fn luminosity(color: &[f32]) -> f32 {
        match color {
            [gray] => *gray,
            [r, g, b] => luminosity([*r, *g, *b]),
            // What the inks take away.
            [c, m, y, k, ..] => (luminosity([*c, *m, *y]) + k - 1.0).max(0.0),
            _ => 0.0,
        }
    }
}

/// Whether a colourant is a process colour (8.6.6.4, 8.6.6.5, Table 71), and
/// then which of cyan, magenta, yellow and black.
fn process_colorant(name: &Name, process: Option<&(ColorSpace, Vec<Name>)>) -> Option<Option<usize>> {
    if let Some((space, names)) = process
        && let Some(index) = names.iter().position(|n| n == name)
    {
        return Some((space.components() == 4).then_some(index));
    }
    ["Cyan", "Magenta", "Yellow", "Black"].iter().position(|n| *name == *n).map(Some)
}

/// What a conversion ends with.
#[derive(Debug, Clone)]
enum Goal {
    Gray,
    Rgb,
    Cmyk,
    Profile(Rc<Reverse>, usize),
}

/// A colour on its way.
#[derive(Debug, Clone, Copy)]
enum Tone {
    /// Values of the goal.
    Direct([f64; 4]),
    Gray(f64),
    Rgb([f64; 3]),
    /// Like `Rgb`, but these are no device colours.
    Srgb([f64; 3]),
    Cmyk([f64; 4]),
    Xyz(Xyz),
}

impl Tone {
    /// What device colours mean if nothing else says it.
    fn xyz(self) -> Xyz {
        match self {
            Self::Xyz(v) => v,
            other => {
                let [r, g, b, _] = Goal::Rgb.reach(other);
                xyz_of_srgb([r, g, b])
            }
        }
    }
}

/// 10.4.2.5
fn rgb_of_cmyk([c, m, y, k]: [f64; 4]) -> [f64; 3] {
    [c, m, y].map(|v| 1.0 - (v + k).min(1.0))
}

impl Goal {
    /// The values of the process colours; those of inks say how much of it
    /// there is.
    fn reach(&self, tone: Tone) -> [f64; 4] {
        let three = |[r, g, b]: [f64; 3]| [r, g, b, 0.0];
        let one = |v: f64| [v, 0.0, 0.0, 0.0];
        match (self, tone) {
            (_, Tone::Direct(values)) => values,
            (Self::Rgb, Tone::Gray(v)) => three([v; 3]),
            (Self::Rgb, Tone::Rgb(v) | Tone::Srgb(v)) => three(v),
            (Self::Rgb, Tone::Cmyk(v)) => three(rgb_of_cmyk(v)),
            (Self::Rgb, Tone::Xyz(v)) => three(srgb_of(v)),
            // 10.4.2.2, 10.4.2.3
            (Self::Gray, Tone::Gray(v)) => one(v),
            (Self::Gray, Tone::Rgb([r, g, b]) | Tone::Srgb([r, g, b])) => one(0.3 * r + 0.59 * g + 0.11 * b),
            (Self::Gray, Tone::Cmyk([c, m, y, k])) => one(1.0 - (0.3 * c + 0.59 * m + 0.11 * y + k).min(1.0)),
            (Self::Gray | Self::Cmyk, Tone::Xyz(v)) => self.reach(Tone::Srgb(srgb_of(v).map(|v| v.clamp(0.0, 1.0)))),
            (Self::Cmyk | Self::Profile(_, 4), Tone::Cmyk(v)) => v,
            (Self::Cmyk | Self::Profile(_, 4), Tone::Gray(v)) => [0.0, 0.0, 0.0, 1.0 - v],
            // 10.4.2.4, with all of the black that is possible.
            (Self::Cmyk, Tone::Rgb(v) | Tone::Srgb(v)) => {
                let k = 1.0 - v[0].max(v[1]).max(v[2]);
                [1.0 - v[0] - k, 1.0 - v[1] - k, 1.0 - v[2] - k, k]
            }
            // Device colours are those of the space around them (11.7.2).
            (Self::Profile(_, 3), Tone::Rgb(v)) => three(v),
            (Self::Profile(_, 3), Tone::Gray(v)) => three([v; 3]),
            (Self::Profile(_, 3), Tone::Cmyk(v)) => three(rgb_of_cmyk(v)),
            (Self::Profile(_, 1), Tone::Gray(v)) => one(v),
            (Self::Profile(..), Tone::Cmyk(v)) => self.reach(Tone::Srgb(rgb_of_cmyk(v))),
            (Self::Profile(..), Tone::Gray(v)) => self.reach(Tone::Srgb([v; 3])),
            (Self::Profile(reverse, _), Tone::Rgb(v) | Tone::Srgb(v)) => reverse.device(xyz_of_srgb(v)),
            (Self::Profile(reverse, _), Tone::Xyz(v)) => reverse.device(v),
        }
    }

    fn process(&self) -> usize {
        match self {
            Self::Gray => 1,
            Self::Rgb => 3,
            Self::Cmyk => 4,
            Self::Profile(_, count) => *count,
        }
    }
}

/// A profile and what was made of it.
struct Known {
    profile: IccProfile,
    made: Vec<(Look, Option<Rc<Transform>>)>,
    reversed: Vec<(Look, Option<Rc<Reverse>>)>,
}

/// All conversions of a picture, and those of the last one.
#[derive(Default)]
pub(crate) struct Converters {
    known: Vec<Known>,
    made: HashMap<ConverterKey, Rc<Converter>>,
    last: HashMap<ConverterKey, Rc<Converter>>,
    /// Whether the one that is made at the moment is exact.
    is_exact: bool,
}

/// What is the same for all steps of a conversion.
struct Task<'t> {
    devices: &'t Devices,
    look: Look,
    blending: &'t Blending,
}

impl Converters {
    /// Begins another picture, and forgets what the last one did not use.
    pub(crate) fn begin(&mut self) {
        self.last = std::mem::take(&mut self.made);
        fn is_used<T>(made: &[(Look, Option<Rc<T>>)]) -> bool {
            made.iter().any(|(_, made)| made.as_ref().is_some_and(|made| Rc::strong_count(made) > 1))
        }
        self.known.retain(|known| is_used(&known.made) || is_used(&known.reversed));
    }

    /// The space where colours are mixed. Device spaces stand for what the
    /// output intent says. `None` if colours cannot be converted to it
    /// (11.3.4).
    pub(crate) fn blending(&mut self, space: &Rc<Space>, devices: &Devices) -> Option<Blending> {
        let index = match &space.space {
            ColorSpace::DeviceGray => 0,
            ColorSpace::DeviceRgb => 1,
            ColorSpace::DeviceCmyk => 2,
            ColorSpace::IccBased(profile)
                if profile.color_space() == IccColorSpace::Rgb
                    && self.transform(profile, LIKE_GROUPS).is_some_and(|transform| is_srgb(&transform)) =>
            {
                return Some(Blending::srgb());
            }
            _ => return self.goal(space, LIKE_GROUPS).map(|_| Blending::of(space)),
        };
        match &devices.output[index] {
            Some(output) => self.blending(output, &Devices::default()),
            None => Some(Blending::of(space)),
        }
    }

    /// `None` if a space cannot be the goal.
    fn goal(&mut self, space: &Space, look: Look) -> Option<Goal> {
        Some(match &space.space {
            ColorSpace::DeviceGray => Goal::Gray,
            ColorSpace::DeviceRgb => Goal::Rgb,
            ColorSpace::DeviceCmyk => Goal::Cmyk,
            ColorSpace::CalGray { gamma, .. } => Goal::Profile(Rc::new(Reverse::of_gray(*gamma)), 1),
            ColorSpace::CalRgb { white_point, gamma, matrix, .. } => {
                let (matrix, adaptation) = (rows(matrix), adaptation(white_point));
                let columns = [0, 1, 2].map(|c| apply(&adaptation, [0, 1, 2].map(|row: usize| matrix[row][c])));
                let matrix = [0, 1, 2].map(|row| [0, 1, 2].map(|c: usize| columns[c][row]));
                Goal::Profile(Rc::new(Reverse::of_rgb(*gamma, &matrix)?), 3)
            }
            ColorSpace::IccBased(profile) => {
                let at = self.known(profile);
                let known = &mut self.known[at];
                let found = known.reversed.iter().find(|(old, _)| *old == look).map(|(_, made)| made.clone());
                let reverse = found.unwrap_or_else(|| {
                    let made = Reverse::new(profile, look.intent, look.compensates).map(Rc::new);
                    known.reversed.push((look, made.clone()));
                    made
                });
                Goal::Profile(reverse?, profile.components())
            }
            _ => return None,
        })
    }

    /// `number` stands for the space.
    pub(crate) fn get(
        &mut self,
        space: &ColorSpace,
        number: u64,
        devices: &Devices,
        look: Look,
        blending: &Blending,
    ) -> Rc<Converter> {
        let of = |spaces: &[Option<Rc<Space>>; 3]| [0, 1, 2].map(|i| spaces[i].as_ref().map_or(0, |s| s.number));
        let ([a, b, c], [d, e, f]) = (of(&devices.defaults), of(&devices.output));
        let key = (number, look, [a, b, c, d, e, f], blending.key());
        if let Some(found) = self.made.get(&key) {
            return Rc::clone(found);
        }
        let converter = self.last.remove(&key).unwrap_or_else(|| {
            self.is_exact = true;
            // It was possible when the blending space was chosen.
            let goal = self.goal(&blending.space, look).unwrap_or(Goal::Rgb);
            let node = self.node(space, true, &Task { devices, look, blending });
            let (spots, is_native) = (blending.spots(), blending.is_native);
            Rc::new(Converter { node, goal, spots, is_native, is_exact: self.is_exact, key, quick: OnceLock::new() })
        });
        self.made.insert(key, Rc::clone(&converter));
        converter
    }

    /// From a space where colours are mixed to another one.
    pub(crate) fn between(&mut self, from: &Blending, to: &Blending, look: Look) -> Option<Rc<Converter>> {
        let none = Devices::default();
        (from.number != to.number).then(|| self.get(&from.space.space, from.space.number, &none, look, to))
    }

    /// The spot colours that a space has, with what they look like: like
    /// their alternate colours (10.8.3). Those in `known` are left out.
    pub(crate) fn inks(&mut self, space: &ColorSpace, devices: &Devices, known: &mut Vec<Ink>) {
        let (names, process): (&[Name], _) = match space {
            ColorSpace::Indexed { base, .. } => return self.inks(base, devices, known),
            ColorSpace::Separation { name, .. } if *name != "All" => (std::slice::from_ref(name), None),
            ColorSpace::DeviceN(n) => (&n.names, n.attributes.as_ref().and_then(|a| a.process.as_ref())),
            _ => return,
        };
        for (i, name) in names.iter().enumerate() {
            let is_known = known.iter().any(|ink| ink.name == name.as_bytes());
            if is_known || *name == "None" || process_colorant(name, process).is_some() {
                continue;
            }
            // A DeviceN space can say what each of its colourants is.
            let single = match space {
                ColorSpace::DeviceN(n) => n
                    .attributes
                    .iter()
                    .flat_map(|a| &a.colorants)
                    .find(|single| matches!(single, ColorSpace::Separation { name: own, .. } if own == name)),
                _ => None,
            };
            let (space, count, at) = single.map_or((space, names.len(), i), |single| (single, 1, 0));
            let node = self.node(space, true, &Task { devices, look: LIKE_GROUPS, blending: &Blending::srgb() });
            let mut light = [[0.0; 3]; INK_STEPS + 1];
            let mut values = vec![0.0; count];
            for (step, light) in light.iter_mut().enumerate() {
                values[at] = step as f64 / INK_STEPS as f64;
                let xyz = node.tone(&values).xyz();
                *light = [0, 1, 2].map(|i| (xyz[i] / D50[i]).clamp(0.0, 1.0) as f32);
            }
            known.push(Ink { name: name.as_bytes().to_vec(), light: Rc::new(light) });
        }
    }

    fn node(&mut self, space: &ColorSpace, defaults: bool, task: &Task<'_>) -> Node {
        if !space.is_device() && *space == task.blending.space.space {
            return Node::Direct;
        }
        match space {
            ColorSpace::DeviceGray => self.device(0, defaults, task),
            ColorSpace::DeviceRgb => self.device(1, defaults, task),
            ColorSpace::DeviceCmyk => self.device(2, defaults, task),
            ColorSpace::CalGray { gamma, .. } => Node::CalGray(*gamma),
            ColorSpace::CalRgb { white_point, gamma, matrix, .. } => {
                Node::CalRgb(*gamma, rows(matrix), adaptation(white_point))
            }
            ColorSpace::Lab { range, .. } => Node::Lab(*range),
            ColorSpace::IccBased(profile) => match self.transform(profile, task.look) {
                Some(transform) => {
                    let is_plain = profile.color_space() == IccColorSpace::Rgb && is_srgb(&transform);
                    if is_plain { Node::Srgb } else { Node::Icc(transform) }
                }
                None => {
                    self.is_exact = false;
                    let same = match profile.color_space() {
                        IccColorSpace::Gray => ColorSpace::DeviceGray,
                        IccColorSpace::Rgb => ColorSpace::DeviceRgb,
                        IccColorSpace::Cmyk => ColorSpace::DeviceCmyk,
                        IccColorSpace::Lab => ColorSpace::lab(D50),
                    };
                    self.node(profile.alternate().unwrap_or(&same), defaults, task)
                }
            },
            ColorSpace::Indexed { base, lookup } => {
                let ranges = base.ranges();
                let node = self.node(base, defaults, task);
                let values = |entry: &[u8]| {
                    let values = entry.iter().zip(&ranges);
                    let values = values.map(|(&v, [low, high])| low + f64::from(v) / 255.0 * (high - low));
                    values.collect::<Vec<_>>()
                };
                let entries = lookup.chunks_exact(ranges.len().max(1)).map(values);
                if matches!(node, Node::All) {
                    let count = task.blending.process + task.blending.spots();
                    let same = entries.map(|values| vec![values.first().copied().unwrap_or(0.0); count]);
                    return Node::IndexedInks(same.collect(), (0..count).map(Some).collect());
                }
                if let Node::Inks(channels) = node {
                    return Node::IndexedInks(entries.collect(), channels);
                }
                let is_plain = node.is_plain();
                Node::Indexed(entries.map(|values| node.tone(&values)).collect(), is_plain)
            }
            ColorSpace::Separation { name, .. } if *name == "All" && task.blending.inks.is_some() => Node::All,
            ColorSpace::Separation { alternate, tint, name } => {
                if let Some(channels) = task.blending.channels_of(std::slice::from_ref(name), None) {
                    return Node::Inks(channels);
                }
                Node::Tint(tint.clone(), 1, Box::new(self.node(alternate, defaults, task)))
            }
            ColorSpace::DeviceN(n) => {
                let process = n.attributes.as_ref().and_then(|a| a.process.as_ref());
                if let Some(channels) = task.blending.channels_of(&n.names, process) {
                    return Node::Inks(channels);
                }
                let alternate = Box::new(self.node(&n.alternate, defaults, task));
                Node::Tint(n.tint.clone(), n.names.len(), alternate)
            }
            ColorSpace::Pattern(_) => Node::Pattern,
        }
    }

    fn device(&mut self, index: usize, defaults: bool, task: &Task<'_>) -> Node {
        if let Some(space) = task.devices.defaults[index].as_ref().filter(|_| defaults) {
            // It can be based on the same device space.
            return self.node(&space.space, false, task);
        }
        // Inside of a group, device colours with as many components are those
        // of the group (11.7.2).
        let blending = &task.blending.space.space;
        if !blending.is_device() && blending.components() == [1, 3, 4][index] {
            return Node::Direct;
        }
        let none = Devices::default();
        let output = &task.devices.output;
        let task = Task { devices: &none, ..*task };
        if let Some(output) = &output[index] {
            return self.node(&output.space, false, &task);
        }
        match (index, output) {
            // For a press, gray is black ink (10.4.2.3).
            (0, [_, _, Some(cmyk)]) => Node::Black(Box::new(self.node(&cmyk.space, false, &task))),
            (0, [_, Some(rgb), _]) => Node::Equal(Box::new(self.node(&rgb.space, false, &task))),
            (0, _) => Node::Gray,
            (1, _) => Node::Rgb,
            _ => Node::Cmyk,
        }
    }

    /// The position of a profile. The same one can have been read several
    /// times.
    fn known(&mut self, profile: &IccProfile) -> usize {
        let is_same = |known: &Known| std::ptr::eq(known.profile.data(), profile.data());
        let found = self.known.iter().position(is_same);
        let found = found.or_else(|| self.known.iter().position(|known| known.profile.data() == profile.data()));
        found.unwrap_or_else(|| {
            self.known.push(Known { profile: profile.clone(), made: Vec::new(), reversed: Vec::new() });
            self.known.len() - 1
        })
    }

    fn transform(&mut self, profile: &IccProfile, look: Look) -> Option<Rc<Transform>> {
        let at = self.known(profile);
        let known = &mut self.known[at];
        if let Some((_, transform)) = known.made.iter().find(|(old, _)| *old == look) {
            return transform.clone();
        }
        let transform = Transform::new(profile, look.intent, look.compensates).map(Rc::new);
        known.made.push((look, transform.clone()));
        transform
    }
}

/// What decides whether a space can be used for a group at all.
const LIKE_GROUPS: Look = Look { intent: RenderingIntent::RelativeColorimetric, compensates: true };

/// `Matrix` of CalRGB, which is written in columns.
fn rows(m: &[f64; 9]) -> Matrix3 {
    [0, 1, 2].map(|row| [m[row], m[row + 3], m[row + 6]])
}

/// Whether a transformation changes nothing that can be seen.
fn is_srgb(transform: &Transform) -> bool {
    (0..6 * 6 * 6u8).all(|i| {
        let color = [i % 6, i / 6 % 6, i / 36].map(|v| f64::from(v) / 5.0);
        transform.srgb(&color).iter().zip(color).all(|(a, b)| (a - b).abs() < 0.6 / 255.0)
    })
}

/// From colours that are seen under `white` to those that look the same
/// under D50 (the linear Bradford method, ICC.1:2010 Annex E).
fn adaptation(white: &Xyz) -> Matrix3 {
    const CONES: Matrix3 = [[0.8951, 0.2664, -0.1614], [-0.7502, 1.7135, 0.0367], [0.0389, -0.0685, 1.0296]];
    const BACK: Matrix3 = [
        [0.986_992_9, -0.147_054_3, 0.159_962_7],
        [0.432_305_3, 0.518_360_3, 0.049_291_2],
        [-0.008_528_7, 0.040_042_8, 0.968_486_7],
    ];
    let (from, to) = (apply(&CONES, *white), apply(&CONES, D50));
    let columns = [0, 1, 2].map(|c| {
        let cones = [0, 1, 2].map(|i| CONES[i][c] * if from[i] > 1e-6 { to[i] / from[i] } else { 1.0 });
        apply(&BACK, cones)
    });
    [0, 1, 2].map(|row| [0, 1, 2].map(|c: usize| columns[c][row]))
}

/// The colour that is current after the space has been selected (Table 73).
pub(crate) fn initial(space: &ColorSpace) -> Vec<f64> {
    match space {
        ColorSpace::DeviceCmyk => vec![0.0, 0.0, 0.0, 1.0],
        ColorSpace::Separation { .. } | ColorSpace::DeviceN(_) => vec![1.0; space.components()],
        _ => space.ranges().iter().map(|[low, high]| 0f64.max(*low).min(*high)).collect(),
    }
}

#[derive(Debug, Clone)]
enum Node {
    /// The space is that of the goal.
    Direct,
    Gray,
    Rgb,
    /// A profile of sRGB.
    Srgb,
    Cmyk,
    /// Gray as black ink.
    Black(Box<Node>),
    /// Gray as equal parts of red, green and blue.
    Equal(Box<Node>),
    CalGray(f64),
    /// Gamma, the matrix of the space, and the adaptation to D50.
    CalRgb([f64; 3], Matrix3, Matrix3),
    /// With the ranges of a* and b*.
    Lab([[f64; 2]; 2]),
    Icc(Rc<Transform>),
    /// The second value is whether the base space is that of the process
    /// colours.
    Indexed(Vec<Tone>, bool),
    /// The channels of a proof for each component.
    Inks(Vec<Option<usize>>),
    /// An Indexed space with the values of the base space.
    IndexedInks(Vec<Vec<f64>>, Vec<Option<usize>>),
    /// All channels of a proof.
    All,
    Tint(Function, usize, Box<Node>),
    Pattern,
}

impl Node {
    /// Whether the values are those of the process colours.
    fn is_plain(&self) -> bool {
        matches!(self, Self::Direct | Self::Cmyk)
    }

    /// The values for the channels of a proof, if they are not a tone.
    fn inks<'n>(&'n self, values: &'n [f64]) -> Option<(&'n [f64], &'n [Option<usize>])> {
        match self {
            Self::Inks(channels) => Some((values, channels)),
            Self::IndexedInks(entries, channels) => {
                let last = entries.len().checked_sub(1)?;
                let index = values.first().map_or(0.0, |v| v.max(0.0)) as usize;
                Some((&entries[index.min(last)], channels))
            }
            _ => None,
        }
    }

    fn tone(&self, values: &[f64]) -> Tone {
        let v = |i: usize| values.get(i).copied().unwrap_or(0.0);
        let unit = |i: usize| v(i).clamp(0.0, 1.0);
        match self {
            Self::Direct => Tone::Direct([unit(0), unit(1), unit(2), unit(3)]),
            Self::Gray => Tone::Gray(unit(0)),
            Self::Rgb => Tone::Rgb([unit(0), unit(1), unit(2)]),
            Self::Srgb => Tone::Srgb([unit(0), unit(1), unit(2)]),
            Self::Cmyk => Tone::Cmyk([unit(0), unit(1), unit(2), unit(3)]),
            Self::Black(cmyk) => cmyk.tone(&[0.0, 0.0, 0.0, 1.0 - unit(0)]),
            Self::Equal(rgb) => rgb.tone(&[unit(0); 3]),
            Self::CalGray(gamma) => Tone::Xyz(D50.map(|white| white * unit(0).powf(*gamma))),
            Self::CalRgb(gamma, matrix, adaptation) => {
                let light = [0, 1, 2].map(|i| unit(i).powf(gamma[i]));
                Tone::Xyz(apply(adaptation, apply(matrix, light)))
            }
            // Both are relative to their white (8.6.5.4).
            Self::Lab([a, b]) => {
                let lab = [v(0).clamp(0.0, 100.0), v(1).max(a[0]).min(a[1]), v(2).max(b[0]).min(b[1])];
                Tone::Xyz(xyz_of_lab(lab))
            }
            Self::Icc(transform) => Tone::Xyz(transform.xyz(values)),
            Self::Indexed(colors, _) => {
                let last = colors.len().saturating_sub(1);
                colors.get((v(0).max(0.0) as usize).min(last)).copied().unwrap_or(Tone::Gray(0.0))
            }
            Self::Tint(function, count, alternate) => {
                let values: Vec<f64> = (0..*count).map(unit).collect();
                function.eval_near(&values).map_or(Tone::Gray(0.5), |values| alternate.tone(&values))
            }
            // Nobody asks for the colour of a pattern, and those of inks are
            // no tones.
            Self::Pattern | Self::Inks(_) | Self::IndexedInks(..) | Self::All => Tone::Gray(0.5),
        }
    }
}

/// From the colours of a space to those that are mixed.
#[derive(Debug)]
pub(crate) struct Converter {
    node: Node,
    goal: Goal,
    /// The spot colours of a proof.
    spots: usize,
    /// Whether the goal are the inks of the press.
    is_native: bool,
    /// Whether all profiles could be used.
    pub(crate) is_exact: bool,
    pub(crate) key: ConverterKey,
    quick: OnceLock<Quick>,
}

/// How to convert many colours of a space where colours are mixed. Which way
/// it is does not depend on how many they are, so that a part of a picture
/// looks like the whole.
#[derive(Debug)]
enum Quick {
    Exact,
    Fast,
    Link(Link),
}

impl Converter {
    /// How many values the colours have.
    pub(crate) fn channels(&self) -> usize {
        self.process() + self.spots
    }

    /// How many of them are the process colour.
    pub(crate) fn process(&self) -> usize {
        self.goal.process()
    }

    /// The channels that a colour says nothing about (11.7.4.3), one bit for
    /// each. They keep what is below if something overprints. `values` are
    /// for the nonzero overprint mode, which is not for images and shadings.
    pub(crate) fn unspecified(&self, values: Option<&[f64]>) -> u32 {
        let (process, all) = (self.process(), ((1u64 << self.channels()) - 1) as u32);
        let spots = all & !((1u32 << process) - 1);
        match &self.node {
            Node::All => 0,
            Node::Inks(channels) | Node::IndexedInks(_, channels) => {
                channels.iter().flatten().fold(all, |keeps, channel| keeps & !(1 << channel))
            }
            node if self.is_native && process == 4 => {
                let is_plain = node.is_plain() || matches!(node, Node::Indexed(_, true));
                match values.filter(|_| is_plain).map(|values| node.tone(values)) {
                    Some(Tone::Direct(inks) | Tone::Cmyk(inks)) => {
                        let zeros = inks.iter().enumerate().filter(|(_, v)| **v == 0.0);
                        zeros.fold(spots, |keeps, (channel, _)| keeps | 1 << channel)
                    }
                    _ => spots,
                }
            }
            _ => spots,
        }
    }

    /// The colour, additive: 1 is the most light, also for inks.
    pub(crate) fn color(&self, values: &[f64], out: &mut [f32]) {
        let process = self.process();
        if matches!(self.node, Node::All) {
            let tint = values.first().copied().unwrap_or(0.0).clamp(0.0, 1.0);
            return out.fill((1.0 - tint) as f32);
        }
        if let Some((tints, channels)) = self.node.inks(values) {
            out.fill(1.0);
            for (tint, channel) in tints.iter().zip(channels) {
                if let Some(out) = channel.and_then(|channel| out.get_mut(channel)) {
                    *out = (1.0 - tint.clamp(0.0, 1.0)) as f32;
                }
            }
            return;
        }
        out.iter_mut().skip(process).for_each(|out| *out = 1.0);
        let color = self.goal.reach(self.node.tone(values));
        for (out, v) in out.iter_mut().zip(color).take(process) {
            let v = v.clamp(0.0, 1.0);
            *out = if process == 4 { 1.0 - v } else { v } as f32;
        }
    }

    pub(crate) fn ink(&self, values: &[f64]) -> Rc<[f32]> {
        let mut out = vec![0.0; self.channels()];
        self.color(values, &mut out);
        out.into()
    }

    /// The same for colours of a space where colours are mixed.
    pub(crate) fn mixed(&self, color: &[f32], out: &mut [f32]) {
        let mut values = [0.0; 4];
        let is_ink = color.len() == 4;
        values.iter_mut().zip(color).for_each(|(v, &c)| *v = f64::from(if is_ink { 1.0 - c } else { c }));
        self.color(&values[..color.len().min(4)], out);
    }

    fn quick(&self, inputs: usize) -> &Quick {
        self.quick.get_or_init(|| {
            if let (Node::Icc(transform), Goal::Rgb) = (&self.node, &self.goal)
                && transform.fast().is_some()
            {
                return Quick::Fast;
            }
            let is_costly = matches!(self.node, Node::Icc(_)) || matches!(self.goal, Goal::Profile(..));
            let link = is_costly.then(|| Link::new(self, &vec![[0.0, 1.0]; inputs])).flatten();
            link.filter(|link| link.is_like(self, inputs)).map_or(Quick::Exact, Quick::Link)
        })
    }

    /// Like [`Self::mixed`], for many colours.
    pub(crate) fn mixed_quickly(&self, color: &[f32], out: &mut [f32]) {
        let mut values = [0.0; 4];
        let is_ink = color.len() == 4;
        values.iter_mut().zip(color).for_each(|(v, &c)| *v = if is_ink { 1.0 - c } else { c });
        let fast = match &self.node {
            Node::Icc(transform) => transform.fast().map(|fast| (transform, fast)),
            _ => None,
        };
        match (self.quick(color.len()), fast) {
            (Quick::Fast, Some((transform, fast))) => {
                let inputs: [f32; 4] = std::array::from_fn(|i| transform.curve(i, f64::from(values[i])));
                out.iter_mut().zip(fast.color(&inputs)).for_each(|(out, v)| *out = v / 255.0);
            }
            (Quick::Link(link), _) => out.iter_mut().zip(link.at(&values)).for_each(|(out, v)| *out = v),
            _ => self.mixed(color, out),
        }
    }

    /// The colour in a proof with spot colours: their light and that of the
    /// process colours are multiplied (10.8.3).
    pub(crate) fn proof(&self, color: &[f32], inks: &Inks) -> [f32; 3] {
        let (process, spots) = color.split_at(color.len() - inks.list.len());
        let is_ink = process.len() == 4;
        let values: Vec<f64> = process.iter().map(|&c| f64::from(if is_ink { 1.0 - c } else { c })).collect();
        let mut xyz = self.node.tone(&values).xyz();
        for (ink, &spot) in inks.list.iter().zip(spots).filter(|(_, spot)| **spot < 1.0) {
            let light = ink.light(spot);
            xyz.iter_mut().zip(light).for_each(|(v, light)| *v *= f64::from(light));
        }
        srgb_of(xyz).map(|v| v.clamp(0.0, 1.0) as f32)
    }

    /// Y of XYZ for a colour of a space where colours are mixed (11.5.3).
    pub(crate) fn light(&self, color: &[f32]) -> f32 {
        let is_ink = color.len() == 4;
        let values: Vec<f64> = color.iter().map(|&c| f64::from(if is_ink { 1.0 - c } else { c })).collect();
        match self.node.tone(&values) {
            Tone::Xyz(v) => v[1] as f32,
            Tone::Srgb(v) => xyz_of_srgb(v)[1] as f32,
            _ => Blending::luminosity(color),
        }
    }
}

/// Colours between the points of a grid, for conversions that take long.
#[derive(Debug)]
pub(crate) struct Link {
    grid: Grid<4>,
}

impl Link {
    /// The colours for parts of the ranges.
    pub(crate) fn new(converter: &Converter, ranges: &[[f64; 2]]) -> Option<Self> {
        if matches!(converter.node, Node::Inks(_) | Node::All) {
            return None;
        }
        let points = match ranges.len() {
            3 => 33usize,
            4 => 17,
            _ => return None,
        };
        let count = points.pow(ranges.len() as u32);
        let node = |mut at: usize| {
            let mut values = vec![0.0; ranges.len()];
            for (value, [low, high]) in values.iter_mut().zip(ranges).rev() {
                *value = low + (at % points) as f64 / (points - 1) as f64 * (high - low);
                at /= points;
            }
            let mut color = [0.0; 4];
            converter.color(&values, &mut color[..converter.process()]);
            color
        };
        Some(Self { grid: Grid::new(vec![points; ranges.len()], (0..count).map(node).collect())? })
    }

    pub(crate) fn at(&self, parts: &[f32]) -> [f32; 4] {
        self.grid.at(parts)
    }

    /// Whether there is no difference that can be seen, if all ranges are
    /// from 0 to 1.
    fn is_like(&self, converter: &Converter, inputs: usize) -> bool {
        (0..500u32).all(|i| {
            let parts = [101, 211, 307, 401].map(|factor| (i * factor % 499) as f32 / 498.0);
            let mut exact = [0.0; 4];
            let values = parts.map(f64::from);
            converter.color(&values[..inputs], &mut exact[..converter.process()]);
            self.at(&parts[..inputs]).iter().zip(exact).all(|(a, b)| (a - b).abs() < 2.5 / 255.0)
        })
    }
}

/// With fewer pixels, images are converted one colour after the other.
const MANY: usize = 50_000;
/// How many colours of an image are remembered: a power of 2.
const REMEMBERED: usize = 1 << 12;

/// With fewer pixels than this, a [`Link`] takes longer.
pub(crate) const VERY_MANY: usize = 200_000;

/// How the colours of an image are found.
enum Way<'i> {
    /// The colours of all values, if there is one component.
    Table(Vec<u8>),
    /// For profiles: the first step for all values of each component.
    Fast(&'i Fast, Vec<Vec<f32>>),
    Link(Link),
    /// One by one. Some are remembered, at places that depend on the samples.
    Single(Vec<Option<u64>>, Vec<u8>),
}

/// The samples of an image as colours.
pub(crate) struct Samples<'i> {
    image: &'i DecodedImage,
    converter: &'i Converter,
    ranges: Vec<[f64; 2]>,
    channels: usize,
    way: Way<'i>,
}

/// For each three channels: the colours of some pixels, with their opacity.
pub(crate) type Chunks = Vec<Vec<[u8; 4]>>;

impl<'i> Samples<'i> {
    pub(crate) fn new(image: &'i DecodedImage, converter: &'i Converter) -> Self {
        let space = image.color_space.as_ref().unwrap_or(&ColorSpace::DeviceGray);
        let ranges = image.decode.clone().unwrap_or_else(|| usual_decode(space, image.bits));
        // 16 bits are more than a picture shows.
        let greatest = (1u16 << image.bits.min(8)) - 1;
        let parts = || (0..=greatest).map(|v| f64::from(v) / f64::from(greatest));
        let pixels = image.width as usize * image.height as usize;
        let channels = converter.channels();
        let mut out = Self { image, converter, ranges, channels, way: Way::Single(Vec::new(), Vec::new()) };
        if image.components == 1 {
            let mut table = vec![0; (usize::from(greatest) + 1) * channels];
            parts().zip(table.chunks_exact_mut(channels)).for_each(|(part, color)| out.color(&[part], color));
            out.way = Way::Table(table);
        } else if let (Node::Icc(transform), Goal::Rgb) = (&converter.node, &converter.goal)
            && pixels > MANY
            && converter.spots == 0
            && let Some(fast) = transform.fast()
        {
            let table = |(c, [low, high]): (usize, &[f64; 2])| {
                parts().map(|part| transform.curve(c, low + part * (high - low))).collect()
            };
            out.way = Way::Fast(fast, out.ranges.iter().enumerate().map(table).collect());
        } else if pixels > VERY_MANY
            && !matches!(converter.node, Node::Direct)
            && let Some(link) = Link::new(converter, &out.ranges)
        {
            out.way = Way::Link(link);
        }
        out
    }

    /// The colour for samples as parts of the greatest value.
    fn color(&self, parts: &[f64], out: &mut [u8]) {
        let values: Vec<f64> = parts.iter().zip(&self.ranges).map(|(p, [low, high])| low + p * (high - low)).collect();
        self.convert(&values, out);
    }

    fn convert(&self, values: &[f64], out: &mut [u8]) {
        let mut color = [0.0; MAX_CHANNELS];
        self.converter.color(values, &mut color[..self.channels]);
        out.iter_mut().zip(color).for_each(|(out, v)| *out = part(v));
    }

    fn pixel(&mut self, values: &[u16], out: &mut [u8]) {
        let bits = self.image.bits;
        let index = |v: u16| usize::from(if bits == 16 { v >> 8 } else { v });
        let greatest = f64::from((1u32 << bits) - 1);
        let channels = self.channels;
        match &mut self.way {
            Way::Table(table) => {
                let at = index(values[0]) * channels;
                out.copy_from_slice(&table[at..at + channels]);
            }
            Way::Fast(fast, tables) => {
                let mut inputs = [0f32; 4];
                for ((input, table), &value) in inputs.iter_mut().zip(tables).zip(values) {
                    *input = table[index(value)];
                }
                out.copy_from_slice(&fast.srgb(&inputs));
            }
            Way::Link(link) => {
                let mut inputs = [0f32; 4];
                inputs.iter_mut().zip(values).for_each(|(input, &v)| *input = f32::from(v) / greatest as f32);
                out.fill(255);
                let process = self.converter.process();
                out[..process].iter_mut().zip(link.at(&inputs)).for_each(|(out, v)| *out = part(v));
            }
            Way::Single(keys, colors) => {
                // Colours with more components are not remembered.
                let key = (values.len() <= 4).then(|| values.iter().fold(0u64, |key, &v| key << 16 | u64::from(v)));
                let at = key.map_or(0, |key| (key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 52) as usize % REMEMBERED);
                if key.is_some() {
                    keys.resize(REMEMBERED, None);
                    colors.resize(REMEMBERED * channels, 0);
                    if keys[at] == key {
                        return out.copy_from_slice(&colors[at * channels..(at + 1) * channels]);
                    }
                }
                let parts: Vec<f64> = values.iter().map(|&v| f64::from(v) / greatest).collect();
                self.color(&parts, out);
                if let (Some(_), Way::Single(keys, colors)) = (key, &mut self.way) {
                    keys[at] = key;
                    colors[at * channels..(at + 1) * channels].copy_from_slice(out);
                }
            }
        }
    }

    /// The original colour of a pixel that was mixed with a matte colour
    /// (11.6.5.2).
    fn unmixed(&self, values: &[u16], matte: &[f64], opacity: f64, out: &mut [u8]) {
        let greatest = f64::from((1u32 << self.image.bits) - 1);
        let values = values.iter().zip(&self.ranges).zip(matte).map(|((&v, &[low, high]), m)| {
            let mixed = low + f64::from(v) / greatest * (high - low);
            (m + (mixed - m) / opacity).max(low.min(high)).min(low.max(high))
        });
        self.convert(&values.collect::<Vec<_>>(), out);
    }

    /// The colours of a row. Samples that the colour key hides are
    /// transparent. `matte` are the matte colour and the opacities.
    pub(crate) fn row(&mut self, y: u32, matte: Option<(&[f64], &[[u8; 1]])>, out: &mut Chunks) {
        out.iter_mut().for_each(Vec::clear);
        let image = self.image;
        let line = row_of(image, y);
        let (width, n) = (image.width as usize, image.components);
        let is_plain = matches!((&self.converter.node, &self.converter.goal), (Node::Rgb | Node::Srgb, Goal::Rgb));
        let is_plain = is_plain && image.decode.is_none() && image.bits == 8 && matte.is_none();
        let is_plain = is_plain && self.converter.spots == 0;
        if is_plain && image.color_key.is_none() {
            out[0].extend(line.as_chunks::<3>().0.iter().take(width).map(|&[r, g, b]| [r, g, b, 255]));
            return;
        }
        let mut values = vec![0u16; n];
        let mut color = [0; MAX_CHANNELS];
        let color = &mut color[..self.channels];
        for x in 0..width {
            for (c, value) in values.iter_mut().enumerate() {
                *value = read_sample(line, x * n + c, image.bits);
            }
            match matte.and_then(|(matte, opacities)| Some((matte, *opacities.get(x)?))) {
                Some((_, [0])) => color.fill(0),
                Some((matte, [opacity])) if opacity < 255 => {
                    self.unmixed(&values, matte, f64::from(opacity) / 255.0, color);
                }
                _ => self.pixel(&values, color),
            }
            let is_hidden = image
                .color_key
                .as_ref()
                .is_some_and(|key| key.iter().zip(&values).all(|([low, high], value)| (low..=high).contains(&value)));
            for (out, three) in out.iter_mut().zip(color.chunks(3)) {
                let at = |i: usize| three.get(i).copied().unwrap_or(0);
                out.push(if is_hidden { [0; 4] } else { [at(0), at(1), at(2), 255] });
            }
        }
    }
}

/// What the samples of an image mean without `Decode` (Table 88).
fn usual_decode(space: &ColorSpace, bits: u8) -> Vec<[f64; 2]> {
    match space {
        ColorSpace::Indexed { .. } => vec![[0.0, f64::from((1u32 << bits) - 1)]],
        _ => space.ranges(),
    }
}

/// The bytes of a row.
pub(crate) fn row_of(image: &DecodedImage, y: u32) -> &[u8] {
    let length = telchar_images::row_bytes(image.width, image.components, image.bits);
    let at = y as usize * length;
    &image.data[at..at + length]
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const CMYK: &[u8] = include_bytes!("../../../tests/fixtures/icc/TelcharTestCMYK.icc");
    const LOOK: Look = Look { intent: RenderingIntent::RelativeColorimetric, compensates: true };

    /// Without default colour spaces and output intents.
    type Rgb = [u8; 3];

    pub(crate) fn converter(space: &ColorSpace) -> Rc<Converter> {
        Converters::default().get(space, 1, &Devices::default(), LOOK, &Blending::srgb())
    }

    fn bytes(converter: &Converter, values: &[f64]) -> Rgb {
        let ink = converter.ink(values);
        [ink[0], ink[1], ink[2]].map(part)
    }

    fn rgb(space: &ColorSpace, values: &[f64]) -> Rgb {
        bytes(&converter(space), values)
    }

    #[test]
    fn device_colors_10_4_2() {
        assert_eq!(rgb(&ColorSpace::DeviceGray, &[0.5]), [128; 3]);
        assert_eq!(rgb(&ColorSpace::DeviceRgb, &[1.0, 0.2, -3.0]), [255, 51, 0]);
        assert_eq!(rgb(&ColorSpace::DeviceCmyk, &[1.0, 0.2, 0.0, 0.2]), [0, 153, 204]);
        assert_eq!(rgb(&ColorSpace::DeviceCmyk, &[0.0, 0.0, 0.0, 1.0]), [0; 3]);
    }

    #[test]
    fn other_spaces() {
        let lab = ColorSpace::lab([0.9505, 1.0, 1.089]);
        assert_eq!(rgb(&lab, &[100.0, 0.0, 0.0]), [255; 3]);
        assert_eq!(rgb(&lab, &[0.0, 0.0, 0.0]), [0; 3]);
        // The middle of sRGB has a lightness of 53.6.
        let gray = rgb(&lab, &[53.585, 0.0, 0.0]);
        assert!(gray.iter().all(|v| v.abs_diff(128) <= 1), "{gray:?}");
        let spot = ColorSpace::spot("Spot", ColorSpace::DeviceRgb, &[1.0, 0.5, 0.0]).unwrap();
        assert_eq!(rgb(&spot, &[1.0]), [255, 128, 0]);
        assert_eq!(initial(&spot), [1.0]);
        let table = ColorSpace::Indexed { base: Box::new(ColorSpace::DeviceRgb), lookup: vec![0, 0, 0, 9, 8, 7] };
        assert_eq!(rgb(&table, &[1.0]), [9, 8, 7]);
        // Too large an index is the last one (8.6.6.3).
        assert_eq!(rgb(&table, &[7.0]), [9, 8, 7]);
    }

    /// The primaries and the white of sRGB, with light instead of its curve.
    #[test]
    fn calibrated_spaces_8_6_5_3() {
        let matrix = [0.4124, 0.2126, 0.0193, 0.3576, 0.7152, 0.1192, 0.1805, 0.0722, 0.9505];
        let white_point = [0.9505, 1.0, 1.089];
        let space = ColorSpace::CalRgb { white_point, black_point: [0.0; 3], gamma: [1.0; 3], matrix };
        assert_eq!(rgb(&space, &[1.0; 3]), [255; 3]);
        assert_eq!(rgb(&space, &[0.0; 3]), [0; 3]);
        let near = |a: Rgb, b: Rgb| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 1);
        let color = rgb(&space, &[1.0, 0.0, 0.215_861]);
        assert!(near(color, [255, 0, 128]), "{color:?}");
        assert_eq!(rgb(&ColorSpace::cal_gray(white_point, 1.0), &[0.215_861]), [128; 3]);
    }

    #[test]
    fn what_device_colors_mean() {
        let space = |space, number| Some(Rc::new(Space { space, number }));
        let profile = ColorSpace::IccBased(IccProfile::parse(CMYK).unwrap());
        let mut all = Converters::default();
        let press = Devices { output: [None, None, space(profile.clone(), 7)], ..Devices::default() };
        let srgb = Blending::srgb();
        let mut color = |device: &ColorSpace, devices: &Devices, values: &[f64]| {
            bytes(&all.get(device, 10 + device.components() as u64, devices, LOOK, &srgb), values)
        };
        let ink = color(&ColorSpace::DeviceCmyk, &press, &[0.0, 0.0, 0.0, 0.7]);
        assert_eq!(ink, rgb(&profile, &[0.0, 0.0, 0.0, 0.7]));
        assert_ne!(ink, rgb(&ColorSpace::DeviceCmyk, &[0.0, 0.0, 0.0, 0.7]));
        // Gray is black ink, and RGB has no meaning there.
        assert_eq!(color(&ColorSpace::DeviceGray, &press, &[0.3]), ink);
        assert_eq!(color(&ColorSpace::DeviceRgb, &press, &[0.2, 0.4, 0.6]), [51, 102, 153]);
        // A default colour space comes first, and can use the device space.
        let name = telchar_syntax::Name::new("Black").unwrap();
        let tint = Function::linear(&[0.0; 4], &[0.0, 0.0, 0.0, 1.0]);
        let gray = ColorSpace::Separation { name, alternate: Box::new(ColorSpace::DeviceCmyk), tint };
        let both = Devices { defaults: [space(gray, 8), None, None], ..press };
        assert_eq!(color(&ColorSpace::DeviceGray, &both, &[0.7]), ink);
        let table = ColorSpace::Indexed { base: Box::new(ColorSpace::DeviceGray), lookup: vec![0, 255] };
        assert_eq!(bytes(&all.get(&table, 20, &both, LOOK, &srgb), &[0.0]), [255; 3]);
    }

    #[test]
    fn profiles_are_read_once() {
        let space = || ColorSpace::IccBased(IccProfile::parse(CMYK).unwrap());
        let none = Devices::default();
        let mut all = Converters::default();
        let transform = |converter: &Converter| match &converter.node {
            Node::Icc(transform) => Rc::as_ptr(transform),
            _ => panic!("no profile"),
        };
        let first = transform(&all.get(&space(), 1, &none, LOOK, &Blending::srgb()));
        assert_eq!(transform(&all.get(&space(), 2, &none, LOOK, &Blending::srgb())), first);
        // Also if only the conversion itself was used in between.
        for _ in 0..3 {
            all.begin();
            assert_eq!(transform(&all.get(&space(), 1, &none, LOOK, &Blending::srgb())), first);
        }
        assert_eq!(transform(&all.get(&space(), 3, &none, LOOK, &Blending::srgb())), first);
        all.begin();
        all.begin();
        assert!(all.made.is_empty() && all.last.is_empty() && all.known.is_empty());
        assert!(matches!(converter(&ColorSpace::srgb().unwrap()).node, Node::Srgb));
    }
}
