//! Transparency groups while they are painted (ISO 32000-2 11.3, 11.4).

use telchar_document::coverage::blend::Mode;
use telchar_document::coverage::raster::{Pixels, Row};

/// The most channels: a process colour and spot colours.
pub(crate) const MAX_CHANNELS: usize = 32;

/// How something is painted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Look {
    pub(crate) opacity: f32,
    pub(crate) mode: Mode,
    /// Whether opacity and soft masks are shape (`AIS`, 11.6.4.3).
    pub(crate) is_shape: bool,
    /// The channels that keep the backdrop (11.7.4.3), one bit for each.
    pub(crate) keeps: u32,
}

/// The shape and the opacity of a point, which contains the shape.
pub(crate) type Cover = [f32; 2];

/// Something with another colour at each pixel.
pub(crate) trait Source {
    /// Writes the colour, which is not multiplied with the opacity.
    fn at(&self, x: i32, y: i32, color: &mut [f32]) -> Cover;
}

/// What limits a row of pixels besides its own shape.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Limits<'l> {
    /// The clipping path.
    pub(crate) clip: Option<&'l [u8]>,
    /// The soft mask.
    pub(crate) soft: Option<&'l [f32]>,
}

/// The pixels of a group, or of the page.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Layer {
    pub(crate) area: Pixels,
    /// The channels, additive.
    pub(crate) channels: usize,
    /// How many of them are the process colour.
    pub(crate) process: usize,
    /// For each pixel the channels, multiplied with the alpha, and the alpha.
    /// The initial backdrop is contained.
    data: Vec<f32>,
    /// The shape and the alpha of the group without its backdrop. `None` if
    /// nobody needs to know.
    own: Option<Vec<Cover>>,
    /// The initial backdrop, like `data`, if it is not transparent.
    backdrop: Option<Vec<f32>>,
    knockout: bool,
}

/// The union of two parts (11.3.7).
fn union(a: f32, b: f32) -> f32 {
    a + b - a * b
}

impl Layer {
    pub(crate) fn bytes(&self) -> usize {
        let own = self.own.as_ref().map_or(0, |own| own.len() * size_of::<Cover>());
        (self.data.len() + self.backdrop.as_ref().map_or(0, Vec::len)) * size_of::<f32>() + own
    }

    /// An isolated group (11.4.5).
    pub(crate) fn new(area: Pixels, process: usize, spots: usize) -> Self {
        let channels = process + spots;
        let data = vec![0.0; area.width() * area.height() * (channels + 1)];
        Self { area, channels, process, data, own: None, backdrop: None, knockout: false }
    }

    /// Everything gets this colour and is opaque.
    pub(crate) fn fill(&mut self, color: &[f32]) {
        for pixel in self.data.chunks_exact_mut(self.channels + 1) {
            let (colors, alpha) = pixel.split_at_mut(self.channels);
            colors.copy_from_slice(color);
            alpha[0] = 1.0;
        }
    }

    /// A group that is painted into this one.
    pub(crate) fn group(&self, area: Pixels, isolated: bool, knockout: bool) -> Self {
        let mut out = Self::new(area, self.process, self.channels - self.process);
        out.knockout = knockout;
        if !isolated {
            // In a knockout group, all have the same backdrop (11.4.6).
            let from = if self.knockout { self.backdrop.as_ref() } else { Some(&self.data) };
            if let Some(from) = from {
                let stride = self.channels + 1;
                let width = area.width() * stride;
                for (y, row) in (area.top..area.bottom).zip(out.data.chunks_exact_mut(width)) {
                    let at = self.index(area.left, y) * stride;
                    row.copy_from_slice(&from[at..at + width]);
                }
                out.backdrop = Some(out.data.clone());
            }
        }
        if self.knockout || out.backdrop.is_some() {
            out.own = Some(vec![[0.0; 2]; area.width() * area.height()]);
        }
        out
    }

    /// The same for a group with other channels, which is isolated.
    pub(crate) fn other_group(&self, area: Pixels, process: usize, spots: usize, knockout: bool) -> Self {
        let mut out = Self::new(area, process, spots);
        out.knockout = knockout;
        out.own = self.knockout.then(|| vec![[0.0; 2]; area.width() * area.height()]);
        out
    }

    fn index(&self, x: i32, y: i32) -> usize {
        (y - self.area.top) as usize * self.area.width() + (x - self.area.left) as usize
    }

    /// How much of an ink there is on paper where the layer is transparent.
    pub(crate) fn tint(&self, x: i32, y: i32, channel: usize) -> f32 {
        let at = self.index(x, y) * (self.channels + 1);
        (self.data[at + self.channels] - self.data[at + channel]).clamp(0.0, 1.0)
    }

    /// The alpha of a pixel, with the initial backdrop.
    pub(crate) fn alpha(&self, x: i32, y: i32) -> f32 {
        self.data[self.index(x, y) * (self.channels + 1) + self.channels]
    }

    /// Paints a row with one colour.
    pub(crate) fn flat(&mut self, row: &Row<'_>, limits: Limits<'_>, color: &[f32], look: &Look) {
        let is_simple = look.mode == Mode::Normal && look.keeps == 0 && self.own.is_none() && !self.knockout;
        let (at, stride) = (self.index(row.x, row.y), self.channels + 1);
        for (i, &coverage) in row.coverage.iter().enumerate() {
            let Some(cover) = covered(coverage, i, limits, look, [1.0; 2]) else { continue };
            if is_simple {
                let pixel = &mut self.data[(at + i) * stride..(at + i + 1) * stride];
                let rest = 1.0 - cover[1];
                pixel.iter_mut().zip(color).for_each(|(out, c)| *out = *out * rest + c * cover[1]);
                pixel[stride - 1] = pixel[stride - 1] * rest + cover[1];
            } else {
                self.composite(at + i, color, cover, look);
            }
        }
    }

    /// Paints a row with the colours of a source.
    pub(crate) fn each(&mut self, row: &Row<'_>, limits: Limits<'_>, source: &dyn Source, look: &Look) {
        let at = self.index(row.x, row.y);
        let mut color = [0.0; MAX_CHANNELS];
        let color = &mut color[..self.channels];
        for (i, &coverage) in row.coverage.iter().enumerate() {
            if coverage == 0 || limits.clip.is_some_and(|clip| clip[i] == 0) {
                continue;
            }
            let own = source.at(row.x + i as i32, row.y, color);
            if let Some(cover) = covered(coverage, i, limits, look, own) {
                self.composite(at + i, color, cover, look);
            }
        }
    }

    /// Adds an object to the group at one pixel (11.4.8).
    fn composite(&mut self, at: usize, color: &[f32], [shape, alpha]: Cover, look: &Look) {
        let (n, stride) = (self.channels, self.channels + 1);
        let (from, to) = (at * stride, (at + 1) * stride);
        let mut backdrop = [0.0; MAX_CHANNELS + 1];
        let backdrop = &mut backdrop[..stride];
        if !self.knockout {
            backdrop.copy_from_slice(&self.data[from..to]);
        } else if let Some(initial) = &self.backdrop {
            backdrop.copy_from_slice(&initial[from..to]);
        }
        let below = backdrop[n];
        let mut mixed = [0.0; MAX_CHANNELS];
        let mixed = &mut mixed[..n];
        mixed.copy_from_slice(color);
        if below > 0.0 && (look.mode != Mode::Normal || look.keeps != 0) {
            let mut plain = [0.0; MAX_CHANNELS];
            let plain = &mut plain[..n];
            plain.iter_mut().zip(&*backdrop).for_each(|(p, b)| *p = (b / below).clamp(0.0, 1.0));
            look.mode.mix(self.process, plain, color, mixed);
            for i in (0..n).filter(|i| look.keeps >> i & 1 == 1) {
                mixed[i] = plain[i];
            }
        }
        let pixel = &mut self.data[from..to];
        // Where the shape is not opaque, a knockout group shows the backdrop.
        let (rest, uncovered) = if self.knockout { (1.0 - shape, shape - alpha) } else { (1.0 - alpha, 0.0) };
        for i in 0..n {
            let source = (1.0 - below) * color[i] + below * mixed[i];
            pixel[i] = pixel[i] * rest + backdrop[i] * uncovered + alpha * source;
        }
        pixel[n] = if self.knockout { pixel[n] * rest + below * uncovered + alpha } else { union(pixel[n], alpha) };
        if let Some(own) = &mut self.own {
            let own = &mut own[at];
            *own = if self.knockout {
                [union(own[0], shape), own[1] * (1.0 - shape) + alpha]
            } else {
                [union(own[0], shape), union(own[1], alpha)]
            };
        }
    }

    /// Adds the tiles of a pattern to each other: at the border between two
    /// of them, each covers a part of the pixels.
    pub(crate) fn add(&mut self, other: &Self) {
        let stride = self.channels + 1;
        let width = other.area.width() * stride;
        for (y, row) in (other.area.top..other.area.bottom).zip(other.data.chunks_exact(width.max(1))) {
            let at = self.index(other.area.left, y) * stride;
            let to = self.data[at..at + width].chunks_exact_mut(stride);
            for (to, from) in to.zip(row.chunks_exact(stride)) {
                let sum = to[stride - 1] + from[stride - 1];
                let part = if sum > 1.0 { 1.0 / sum } else { 1.0 };
                to.iter_mut().zip(from).for_each(|(to, from)| *to = (*to + from) * part);
            }
        }
    }
}

/// The shape and the alpha of an object at one pixel (11.3.7); `None` if it
/// is not there.
fn covered(coverage: u8, i: usize, limits: Limits<'_>, look: &Look, own: Cover) -> Option<Cover> {
    let mut part = f32::from(coverage) / 255.0;
    if let Some(clip) = limits.clip {
        part *= f32::from(clip[i]) / 255.0;
    }
    let opacity = look.opacity * limits.soft.map_or(1.0, |soft| soft[i]);
    let [shape, alpha] = own.map(|v| v * part);
    let alpha = alpha * opacity;
    let shape = if look.is_shape { shape * opacity } else { shape };
    (shape > 0.0).then_some([shape, alpha])
}

impl Source for Layer {
    /// The result without the initial backdrop (11.4.8).
    fn at(&self, x: i32, y: i32, color: &mut [f32]) -> Cover {
        let (at, stride) = (self.index(x, y), self.channels + 1);
        let pixel = &self.data[at * stride..(at + 1) * stride];
        let all = pixel[self.channels];
        let [shape, alpha] = self.own.as_ref().map_or([all; 2], |own| own[at]);
        if alpha <= 0.0 {
            color.fill(0.0);
            return [shape, 0.0];
        }
        color.iter_mut().zip(pixel).for_each(|(c, p)| *c = p / all);
        if let Some(backdrop) = &self.backdrop {
            let below = &backdrop[at * stride..(at + 1) * stride];
            let before = below[self.channels];
            if before > 0.0 {
                let more = before / alpha - before;
                color.iter_mut().zip(below).for_each(|(c, b)| *c += (*c - b / before) * more);
            }
        }
        color.iter_mut().for_each(|c| *c = c.clamp(0.0, 1.0));
        [shape, alpha]
    }
}
