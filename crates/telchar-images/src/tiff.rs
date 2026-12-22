//! TIFF files (revision 6.0 with its supplements, and BigTIFF), such as
//! scans with several pages.
//!
//! Strips and tiles, samples together or in planes, 1 to 16 bits, and the usual
//! kinds of compression. What is not known raises `Unsupported`.

use crate::gif::decode_low_lzw;
use crate::image::{ColorSpace, Image, read_sample, row_bytes, write_sample};
use crate::jpeg::inspect_jpeg;
use std::borrow::Cow;
use std::collections::HashSet;
use std::ops::Range;
use telchar_filters::{CcittParams, decode_ccitt, decode_jpeg, decode_lzw, decode_zlib};
use telchar_syntax::{Error, ErrorKind, Result};

/// What decoded data may have beyond the pixels before it is an error.
const SLACK: usize = 1 << 20;
/// The same for all blocks of a page together: many can use the same data.
const TOTAL_SLACK: usize = 1 << 26;
/// The greatest number of samples for a pixel.
const MAX_SAMPLES: usize = 32;
/// The greatest width of an image and its tiles.
const MAX_WIDTH: usize = 1 << 22;

mod tag {
    pub(super) const NEW_SUBFILE_TYPE: u16 = 254;
    pub(super) const SUBFILE_TYPE: u16 = 255;
    pub(super) const WIDTH: u16 = 256;
    pub(super) const LENGTH: u16 = 257;
    pub(super) const BITS: u16 = 258;
    pub(super) const COMPRESSION: u16 = 259;
    pub(super) const PHOTOMETRIC: u16 = 262;
    pub(super) const FILL_ORDER: u16 = 266;
    pub(super) const STRIP_OFFSETS: u16 = 273;
    pub(super) const ORIENTATION: u16 = 274;
    pub(super) const SAMPLES: u16 = 277;
    pub(super) const ROWS_PER_STRIP: u16 = 278;
    pub(super) const STRIP_COUNTS: u16 = 279;
    pub(super) const X_RESOLUTION: u16 = 282;
    pub(super) const Y_RESOLUTION: u16 = 283;
    pub(super) const PLANAR: u16 = 284;
    pub(super) const T4_OPTIONS: u16 = 292;
    pub(super) const RESOLUTION_UNIT: u16 = 296;
    pub(super) const PREDICTOR: u16 = 317;
    pub(super) const COLOR_MAP: u16 = 320;
    pub(super) const TILE_WIDTH: u16 = 322;
    pub(super) const TILE_LENGTH: u16 = 323;
    pub(super) const TILE_OFFSETS: u16 = 324;
    pub(super) const TILE_COUNTS: u16 = 325;
    pub(super) const INK_SET: u16 = 332;
    pub(super) const EXTRA_SAMPLES: u16 = 338;
    pub(super) const SAMPLE_FORMAT: u16 = 339;
    pub(super) const JPEG_TABLES: u16 = 347;
    pub(super) const YCC_COEFFICIENTS: u16 = 529;
    pub(super) const YCC_SUBSAMPLING: u16 = 530;
    pub(super) const REFERENCE: u16 = 532;
    pub(super) const ICC_PROFILE: u16 = 34675;
}

fn err(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidStream, format!("TIFF: {}", m.into()))
}

fn unsupported(m: impl std::fmt::Display) -> Error {
    Error::unsupported("8.9", format!("TIFF: {m}"))
}

/// Whether `data` starts with the signature of a TIFF or BigTIFF file.
#[must_use]
pub fn is_tiff(data: &[u8]) -> bool {
    [b"II*\0", b"MM\0*", b"II+\0", b"MM\0+"].iter().any(|signature| data.starts_with(&signature[..]))
}

/// A field of a page.
#[derive(Debug, Clone)]
struct Field {
    tag: u16,
    kind: u16,
    /// Where the values are.
    place: Range<usize>,
}

/// A TIFF file. Its pages are decoded one by one.
///
/// ```no_run
/// use telchar_images::{DEFAULT_MAX_PIXELS, TiffFile};
///
/// let data = std::fs::read("scan.tif").unwrap();
/// let file = TiffFile::parse(&data)?;
/// for page in 0..file.page_count() {
///     let image = file.decode(page, DEFAULT_MAX_PIXELS)?;
///     println!("{} x {} pixels, {:?} per inch", image.width, image.height, file.resolution(page));
/// }
/// # Ok::<(), telchar_syntax::Error>(())
/// ```
#[derive(Debug, Clone)]
pub struct TiffFile<'a> {
    data: &'a [u8],
    is_little: bool,
    pages: Vec<Vec<Field>>,
}

/// How the samples of a page are stored.
struct Layout {
    width: usize,
    height: usize,
    samples: usize,
    bits: u8,
    compression: u64,
    photometric: u64,
    /// Whether each block only has one sample of the pixels.
    is_planar: bool,
    /// Width and height of the blocks: strips or tiles.
    block: (usize, usize),
    is_tiled: bool,
    /// How many pixels share a colour, across and down, for YCbCr.
    subsampling: (usize, usize),
}

impl<'a> TiffFile<'a> {
    /// Finds the pages of a file. Small versions of pages and masks, which some
    /// files have as well, do not count.
    pub fn parse(data: &'a [u8]) -> Result<Self> {
        if !is_tiff(data) {
            return Err(err("missing signature"));
        }
        let is_big = data[2] == 43 || data[3] == 43;
        let mut file = Self { data, is_little: data[0] == b'I', pages: Vec::new() };
        let mut next = if is_big {
            if (file.number(4, 2)?, file.number(6, 2)?) != (8, 0) {
                return Err(err("the header is invalid"));
            }
            file.number(8, 8)?
        } else {
            file.number(4, 4)?
        };
        let (count_size, entry_size, offset_size) = if is_big { (8, 20, 8) } else { (2, 12, 4) };
        let (mut seen, mut entries) = (HashSet::new(), 0usize);
        while next != 0 {
            if !seen.insert(next) {
                return Err(err("the pages refer to each other in a circle"));
            }
            let at = usize::try_from(next).ok().filter(|at| *at < data.len());
            let at = at.ok_or_else(|| err("a page is not in the file"))?;
            let count = file.number(at, count_size)? as usize;
            // Real pages do not overlap.
            entries = entries.saturating_add(count);
            if entries > data.len() / entry_size {
                return Err(err("a page is not complete"));
            }
            let first = at + count_size;
            let mut fields = Vec::with_capacity(count);
            for entry in (0..count).map(|i| first + i * entry_size) {
                fields.push(file.field(entry, offset_size)?);
            }
            next = file.number(first + count * entry_size, offset_size)?;
            let page = Page { file: &file, fields: &fields };
            let is_part = page.one(tag::NEW_SUBFILE_TYPE, 0)? & 0b101 != 0 || page.one(tag::SUBFILE_TYPE, 1)? == 2;
            if !is_part {
                file.pages.push(fields);
            }
        }
        if file.pages.is_empty() {
            return Err(err("the file has no page"));
        }
        Ok(file)
    }

    /// How many pages there are.
    #[must_use]
    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// Pixels per inch, horizontally and vertically, if the page (from 0)
    /// says it.
    #[must_use]
    pub fn resolution(&self, page: usize) -> Option<(f64, f64)> {
        let page = self.page(page).ok()?;
        let unit = match page.one(tag::RESOLUTION_UNIT, 2).ok()? {
            2 => 1.0,
            3 => 2.54,
            _ => return None,
        };
        let value = |tag| page.fractions(tag).ok()??.first().map(|v| v * unit).filter(|v| v.is_finite() && *v > 0.0);
        let (x, y) = (value(tag::X_RESOLUTION)?, value(tag::Y_RESOLUTION)?);
        Some(if page.one(tag::ORIENTATION, 1).ok()? >= 5 { (y, x) } else { (x, y) })
    }

    /// Whether a page (from 0) is stored with a facsimile code: CCITT Group
    /// 3 or 4.
    #[must_use]
    pub fn is_fax(&self, page: usize) -> bool {
        self.page(page).and_then(|page| page.one(tag::COMPRESSION, 1)).is_ok_and(|code| (2..=4).contains(&code))
    }

    /// The ICC profile of a page (from 0), which is not checked.
    pub fn icc_profile(&self, page: usize) -> Result<Option<Vec<u8>>> {
        self.page(page)?.bytes(tag::ICC_PROFILE).map(|profile| profile.map(<[u8]>::to_vec))
    }

    /// The page (from 0) as a JPEG file, if it is stored as a single JPEG image
    /// that looks the same on its own: gray, RGB or YCbCr, and upright.
    pub fn jpeg(&self, page: usize) -> Result<Option<Vec<u8>>> {
        let page = self.page(page)?;
        let layout = page.layout()?;
        let (width, height) = (layout.width, layout.height);
        let is_single = layout.compression == 7 && layout.block.0 == width && layout.block.1 >= height;
        let components = match layout.photometric {
            1 => 1,
            2 | 6 => 3,
            _ => return Ok(None),
        };
        let is_plain = !layout.is_planar && layout.samples == components && page.one(tag::ORIENTATION, 1)? == 1;
        if !is_single || !is_plain {
            return Ok(None);
        }
        let mut data = page.jpeg_block(page.block(0, &layout, 1)?)?.into_owned();
        let Ok(info) = inspect_jpeg(&data) else { return Ok(None) };
        let same = (usize::from(info.width), usize::from(info.height), usize::from(info.components));
        if same != (width, height, components) {
            return Ok(None);
        }
        // Readers expect YCbCr, unless the marker of Adobe says otherwise.
        if layout.photometric == 2 && info.adobe_transform.is_none() {
            data.splice(2..2, *b"\xFF\xEE\x00\x0EAdobe\x00\x64\x00\x00\x00\x00\x00");
        }
        Ok(Some(data))
    }

    /// Decodes a page (from 0). `max_pixels` bounds width x height.
    ///
    /// Gray, RGB, CMYK and colours of a table stay what they are, YCbCr
    /// becomes RGB. Opacity becomes a soft mask. The image is turned upright,
    /// if the file says how.
    pub fn decode(&self, page: usize, max_pixels: u64) -> Result<Image> {
        let page = self.page(page)?;
        let layout = page.layout()?;
        if (layout.width as u64).saturating_mul(layout.height as u64) > max_pixels {
            let message = format!("TIFF: {} x {} pixels exceed the limit", layout.width, layout.height);
            return Err(Error::new(ErrorKind::LimitExceeded, message));
        }
        let planes = page.planes(&layout)?;
        let mut image = page.image(&layout, planes)?;
        image.icc_profile = page.bytes(tag::ICC_PROFILE)?.map(<[u8]>::to_vec);
        match page.one(tag::ORIENTATION, 1)? {
            orientation @ 2..=8 => turned(&image, orientation),
            _ => Ok(image),
        }
    }

    fn page(&self, page: usize) -> Result<Page<'_, 'a>> {
        let fields = self.pages.get(page);
        let fields =
            fields.ok_or_else(|| Error::new(ErrorKind::OutOfRange, format!("TIFF: there is no page {page}")))?;
        Ok(Page { file: self, fields })
    }

    /// An unsigned number of 1 to 8 bytes.
    fn number(&self, at: usize, size: usize) -> Result<u64> {
        let bytes = at.checked_add(size).and_then(|end| self.data.get(at..end));
        let bytes = bytes.ok_or_else(|| err("the file ends too early"))?;
        Ok(self.value(bytes))
    }

    fn value(&self, bytes: &[u8]) -> u64 {
        let join = |all: u64, byte: &u8| all << 8 | u64::from(*byte);
        if self.is_little { bytes.iter().rev().fold(0, join) } else { bytes.iter().fold(0, join) }
    }

    fn field(&self, at: usize, offset_size: usize) -> Result<Field> {
        let (tag, kind) = (self.number(at, 2)? as u16, self.number(at + 2, 2)? as u16);
        let count = self.number(at + 4, offset_size)?;
        let length = usize::try_from(count).ok().and_then(|count| count.checked_mul(size_of(kind)));
        let here = at + 4 + offset_size;
        let place = match length {
            Some(length) if length <= offset_size => Some(here..here + length),
            Some(length) => {
                let start = usize::try_from(self.number(here, offset_size)?).ok();
                start.and_then(|start| Some(start..start.checked_add(length)?))
            }
            None => None,
        };
        // Fields that are not needed may be damaged.
        Ok(Field { tag, kind, place: place.unwrap_or(usize::MAX..usize::MAX) })
    }
}

/// The bytes of a value; 0 for unknown types.
fn size_of(kind: u16) -> usize {
    match kind {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 | 13 => 4,
        5 | 10 | 12 | 16..=18 => 8,
        _ => 0,
    }
}

struct Page<'f, 'a> {
    file: &'f TiffFile<'a>,
    fields: &'f [Field],
}

impl<'a> Page<'_, 'a> {
    fn find(&self, tag: u16) -> Option<&Field> {
        self.fields.iter().find(|field| field.tag == tag)
    }

    fn bytes(&self, tag: u16) -> Result<Option<&'a [u8]>> {
        let Some(field) = self.find(tag) else { return Ok(None) };
        let bytes = self.file.data.get(field.place.clone());
        bytes.map(Some).ok_or_else(|| err(format!("the field {tag} is not in the file")))
    }

    /// Unsigned integers.
    fn numbers(&self, tag: u16) -> Result<Option<Vec<u64>>> {
        let (Some(field), Some(bytes)) = (self.find(tag), self.bytes(tag)?) else { return Ok(None) };
        if !matches!(field.kind, 1 | 3 | 4 | 13 | 16 | 18) {
            return Err(err(format!("the field {tag} has the wrong type")));
        }
        Ok(Some(bytes.chunks_exact(size_of(field.kind)).map(|value| self.file.value(value)).collect()))
    }

    /// The first number of a field.
    fn one(&self, tag: u16, default: u64) -> Result<u64> {
        Ok(self.numbers(tag)?.and_then(|numbers| numbers.first().copied()).unwrap_or(default))
    }

    fn fractions(&self, tag: u16) -> Result<Option<Vec<f64>>> {
        let (Some(field), Some(bytes)) = (self.find(tag), self.bytes(tag)?) else { return Ok(None) };
        if field.kind != 5 {
            return self.numbers(tag).map(|numbers| numbers.map(|n| n.into_iter().map(|n| n as f64).collect()));
        }
        let fraction = |value: &[u8; 8]| self.file.value(&value[..4]) as f64 / self.file.value(&value[4..]) as f64;
        Ok(Some(bytes.as_chunks::<8>().0.iter().map(fraction).collect()))
    }

    fn layout(&self) -> Result<Layout> {
        let size = |tag: u16, what: &str| -> Result<usize> {
            let value = self.one(tag, 0)?;
            let value = u32::try_from(value).ok().filter(|v| *v > 0);
            value.map(|v| v as usize).ok_or_else(|| err(format!("the {what} is missing or invalid")))
        };
        let (width, height) = (size(tag::WIDTH, "width")?, size(tag::LENGTH, "height")?);
        let samples = self.one(tag::SAMPLES, 1)? as usize;
        if samples == 0 || samples > MAX_SAMPLES {
            return Err(unsupported(format!("{samples} samples for each pixel")));
        }
        let bits = self.numbers(tag::BITS)?.unwrap_or_else(|| vec![1]);
        let first = bits.first().copied().unwrap_or(1);
        if !matches!(first, 1 | 2 | 4 | 8 | 16) || bits.iter().any(|b| *b != first) {
            return Err(unsupported(format!("samples with {bits:?} bits")));
        }
        if self.numbers(tag::SAMPLE_FORMAT)?.is_some_and(|formats| formats.iter().any(|f| !matches!(f, 1 | 4))) {
            return Err(unsupported("samples with a sign or a fraction"));
        }
        let compression = self.one(tag::COMPRESSION, 1)?;
        let photometric = self.numbers(tag::PHOTOMETRIC)?.and_then(|p| p.first().copied());
        let photometric = match (photometric, compression) {
            (Some(value), _) => value,
            // Faxes are white where nothing is.
            (None, 2..=4) => 0,
            (None, _) => return Err(err("the meaning of the samples is missing")),
        };
        let is_planar = match self.one(tag::PLANAR, 1)? {
            1 => false,
            2 => samples > 1,
            _ => return Err(err("the arrangement of the samples is invalid")),
        };
        let is_tiled = self.find(tag::TILE_WIDTH).is_some();
        let block = if is_tiled {
            let block = (size(tag::TILE_WIDTH, "width of the tiles")?, size(tag::TILE_LENGTH, "height of the tiles")?);
            if block.0 % 8 != 0 {
                return Err(err("the width of the tiles is not a multiple of 16"));
            }
            block
        } else {
            let rows = self.one(tag::ROWS_PER_STRIP, u64::from(u32::MAX))?;
            (width, usize::try_from(rows).unwrap_or(usize::MAX).clamp(1, height))
        };
        if width.max(block.0) > MAX_WIDTH {
            return Err(Error::new(ErrorKind::LimitExceeded, "TIFF: the image is too wide"));
        }
        // JPEG data state it themselves.
        let subsampling = match self.numbers(tag::YCC_SUBSAMPLING)?.as_deref() {
            _ if photometric != 6 || compression == 7 => (1, 1),
            None => (2, 2),
            Some([across @ (1 | 2 | 4), down @ (1 | 2 | 4)]) => (*across as usize, *down as usize),
            Some(_) => return Err(err("the size of the colour samples is invalid")),
        };
        Ok(Layout {
            width,
            height,
            samples,
            bits: first as u8,
            compression,
            photometric,
            is_planar,
            block,
            is_tiled,
            subsampling,
        })
    }

    /// The data of a block. `blocks` is the number of all.
    fn block(&self, index: usize, layout: &Layout, blocks: usize) -> Result<&'a [u8]> {
        let (offsets, counts) = match layout.is_tiled {
            true => (tag::TILE_OFFSETS, tag::TILE_COUNTS),
            false => (tag::STRIP_OFFSETS, tag::STRIP_COUNTS),
        };
        let value = |tag: u16| -> Result<Option<usize>> {
            let (Some(field), Some(bytes)) = (self.find(tag), self.bytes(tag)?) else { return Ok(None) };
            let size = size_of(field.kind);
            if !matches!(field.kind, 3 | 4 | 13 | 16 | 18) {
                return Err(err(format!("the field {tag} has the wrong type")));
            }
            let value = bytes.chunks_exact(size).nth(index).map(|value| self.file.value(value));
            let value = value.and_then(|value| usize::try_from(value).ok());
            value.map(Some).ok_or_else(|| err("there are not enough strips or tiles"))
        };
        let start = value(offsets)?.ok_or_else(|| err("the places of the strips or tiles are missing"))?;
        let rest = self.file.data.get(start..).ok_or_else(|| err("a strip or tile is not in the file"))?;
        match value(counts)? {
            Some(length) => rest.get(..length).ok_or_else(|| err("a strip or tile is not in the file")),
            // Old files do not state the length.
            None if blocks == 1 => Ok(rest),
            None => Err(err("the lengths of the strips or tiles are missing")),
        }
    }

    /// A block as a JPEG file, with the tables that all blocks share.
    fn jpeg_block(&self, data: &'a [u8]) -> Result<Cow<'a, [u8]>> {
        match self.bytes(tag::JPEG_TABLES)? {
            Some(tables) if tables.len() > 4 && data.len() > 2 => {
                let tables = tables.strip_suffix(&[0xFF, 0xD9]).unwrap_or(tables);
                Ok(Cow::Owned([tables, &data[2..]].concat()))
            }
            _ => Ok(Cow::Borrowed(data)),
        }
    }

    /// The samples of all pixels, in one plane with all samples or in one for
    /// each sample. Samples with 16 bits begin with the high byte.
    fn planes(&self, layout: &Layout) -> Result<Vec<Vec<u8>>> {
        let (count, samples) = if layout.is_planar { (layout.samples, 1) } else { (1, layout.samples) };
        let predictor = match (self.one(tag::PREDICTOR, 1)?, layout.compression) {
            (2, 5 | 8 | 32946) if layout.bits >= 8 && layout.subsampling == (1, 1) => true,
            (2 | 3, 5 | 8 | 32946) => return Err(unsupported("this prediction of samples")),
            _ => false,
        };
        let is_reversed = self.one(tag::FILL_ORDER, 1)? == 2 && layout.compression != 7;
        let (across, down) = (layout.width.div_ceil(layout.block.0), layout.height.div_ceil(layout.block.1));
        let blocks = across.saturating_mul(down).saturating_mul(count);
        let row = row_bytes(layout.width as u32, samples, layout.bits);
        let mut planes = vec![Vec::new(); count];
        let mut slack = TOTAL_SLACK;
        for (number, plane) in planes.iter_mut().enumerate() {
            for index in 0..across * down {
                let data = self.block(number * across * down + index, layout, blocks)?;
                let data = if is_reversed {
                    Cow::Owned(data.iter().map(|byte| byte.reverse_bits()).collect())
                } else {
                    Cow::Borrowed(data)
                };
                let (x, y) = (index % across * layout.block.0, index / across * layout.block.1);
                let rows = layout.block.1.min(layout.height - y);
                // Tiles are complete at the edges too.
                let stored = if layout.is_tiled { layout.block.1 } else { rows };
                let mut block = self.decoded(data, layout, samples, stored, &mut slack)?;
                let length = row_bytes(layout.block.0 as u32, samples, layout.bits);
                if layout.bits == 16 && self.file.is_little {
                    block.as_chunks_mut::<2>().0.iter_mut().for_each(|pair| pair.swap(0, 1));
                }
                if predictor {
                    block.chunks_exact_mut(length).for_each(|row| add_up(row, samples, layout.bits));
                }
                // Memory is only used for what the file has.
                plane.resize(plane.len().max((y + rows) * row), 0);
                let start = x * samples * usize::from(layout.bits) / 8;
                let length_used = length.min(row - start);
                for (i, line) in block.chunks_exact(length).take(rows).enumerate() {
                    plane[(y + i) * row + start..][..length_used].copy_from_slice(&line[..length_used]);
                }
            }
        }
        Ok(planes)
    }

    /// The bytes of a block of `rows` rows without compression. `slack` is
    /// what the blocks may still have beyond their pixels.
    fn decoded(
        &self,
        data: Cow<'a, [u8]>,
        layout: &Layout,
        samples: usize,
        rows: usize,
        slack: &mut usize,
    ) -> Result<Vec<u8>> {
        let width = layout.block.0;
        let (h, v) = layout.subsampling;
        let is_shared = layout.subsampling != (1, 1);
        if is_shared && (layout.is_planar || layout.bits != 8 || samples != 3) {
            return Err(unsupported("this arrangement of YCbCr samples"));
        }
        let length = if is_shared {
            width.div_ceil(h).checked_mul(rows.div_ceil(v)).and_then(|units| units.checked_mul(h * v + 2))
        } else {
            row_bytes(width as u32, samples, layout.bits).checked_mul(rows)
        };
        let length = length.ok_or_else(|| Error::new(ErrorKind::LimitExceeded, "TIFF: the image is too large"))?;
        let most = length.saturating_add(SLACK.min(*slack));
        let fax = |params: CcittParams| -> Result<Vec<u8>> {
            if layout.bits != 1 || samples != 1 {
                return Err(err("only images with 1 bit can be facsimiles"));
            }
            let (columns, rows) = (width as u32, rows as u32);
            let params = CcittParams { columns, rows, end_of_block: false, black_is_1: true, ..params };
            decode_ccitt(&data, &params, most)
        };
        let mut out = match layout.compression {
            1 => data[..length.min(data.len())].to_vec(),
            2 => fax(CcittParams { byte_align: true, ..CcittParams::default() })?,
            3 => {
                let k = i32::from(self.one(tag::T4_OPTIONS, 0)? & 1 != 0);
                fax(CcittParams { k, end_of_line: true, ..CcittParams::default() })?
            }
            4 => fax(CcittParams { k: -1, ..CcittParams::default() })?,
            // Before revision 6.0, the codes began with the lowest bit.
            5 if data.first() == Some(&0) && data.get(1).is_some_and(|byte| byte & 1 != 0) => {
                decode_low_lzw(&data, 8, length)?
            }
            5 => decode_lzw(&data, true, most)?,
            7 => {
                let Cow::Borrowed(data) = data else { return Err(err("JPEG data cannot be reversed")) };
                if layout.bits != 8 || (layout.photometric == 6 && (layout.is_planar || samples != 3)) {
                    return Err(unsupported("this kind of JPEG data"));
                }
                let image = decode_jpeg(
                    &self.jpeg_block(data)?,
                    Some(layout.photometric == 6),
                    most.max(length.saturating_mul(2)),
                )?;
                let (w, h) = (image.width as usize, image.height as usize);
                if image.components != samples || w < width || h < rows {
                    return Err(err("the JPEG data do not fit the image"));
                }
                *slack = slack.saturating_sub(image.samples.len().saturating_sub(length));
                let lines = image.samples.chunks_exact(w * samples).take(rows);
                lines.flat_map(|line| &line[..width * samples]).copied().collect()
            }
            8 | 32946 => decode_zlib(&data, most)?,
            32773 => unpack_bits(&data, length),
            code => {
                let name = match code {
                    6 => "old JPEG data",
                    34661 | 34715 => "JBIG2 data",
                    34712 | 33003 | 33005 => "JPEG 2000 data",
                    34925 => "LZMA data",
                    50000 => "Zstandard data",
                    50001 | 34927 => "WebP data",
                    _ => return Err(unsupported(format!("the compression {code}"))),
                };
                return Err(unsupported(name));
            }
        };
        if out.len() < length {
            return Err(err("a strip or tile is not complete"));
        }
        *slack = slack.saturating_sub(out.len() - length);
        out.truncate(length);
        Ok(if is_shared { spread(&out, width, rows, (h, v)) } else { out })
    }

    /// Colours and opacity.
    fn image(&self, layout: &Layout, mut planes: Vec<Vec<u8>>) -> Result<Image> {
        let (bits, samples) = (layout.bits, layout.samples);
        let (color, components) = match layout.photometric {
            0 | 1 => (ColorSpace::Gray, 1),
            2 | 6 => (ColorSpace::Rgb, 3),
            3 => (ColorSpace::Indexed { palette: self.palette(bits)? }, 1),
            5 if self.one(tag::INK_SET, 1)? == 1 => (ColorSpace::Cmyk, 4),
            5 => return Err(unsupported("inks other than CMYK")),
            8..=10 => return Err(unsupported("L*a*b* colours")),
            32803 | 34892 => return Err(unsupported("raw data of a camera")),
            code => return Err(unsupported(format!("samples with the meaning {code}"))),
        };
        if samples < components {
            return Err(err("there are not enough samples for the colours"));
        }
        let extra = self.numbers(tag::EXTRA_SAMPLES)?.unwrap_or_default();
        let opacity = extra.iter().take(samples - components).position(|kind| matches!(kind, 1 | 2));
        let is_mixed = opacity.is_some_and(|i| extra[i] == 1);
        let opacity = opacity.map(|i| components + i);

        let row = row_bytes(layout.width as u32, components, bits);
        let (mut data, mut alpha) = (Vec::new(), None);
        if samples == components && planes.len() == 1 {
            data = planes.swap_remove(0);
        } else {
            // Where a sample is.
            let stored = if planes.len() == 1 { samples } else { 1 };
            let stored_row = row_bytes(layout.width as u32, stored, bits);
            let sample = |x: usize, y: usize, c: usize| {
                let (plane, at) = if stored == 1 { (c, x) } else { (0, x * samples + c) };
                read_sample(&planes[plane][y * stored_row..], at, bits)
            };
            data.resize(row * layout.height, 0);
            for (y, line) in data.chunks_exact_mut(row).enumerate() {
                for x in 0..layout.width {
                    (0..components).for_each(|c| write_sample(line, x * components + c, bits, sample(x, y, c)));
                }
            }
            if let Some(c) = opacity {
                let greatest = (1u32 << bits) - 1;
                let values = (0..layout.height).flat_map(|y| (0..layout.width).map(move |x| (x, y)));
                let values = values.map(|(x, y)| sample(x, y, c));
                let values: Vec<u8> = match bits {
                    16 => values.flat_map(u16::to_be_bytes).collect(),
                    _ => values.map(|value| (u32::from(value) * 255 / greatest) as u8).collect(),
                };
                alpha = Some(values);
            }
        }
        match layout.photometric {
            0 => data.iter_mut().for_each(|byte| *byte = !*byte),
            6 if layout.compression != 7 => self.to_rgb(&mut data, bits)?,
            _ => {}
        }
        let mut image = Image::new(layout.width as u32, layout.height as u32, color, bits, data)?;
        if let Some(alpha) = alpha {
            if is_mixed {
                separate(&mut image, &alpha, if layout.photometric == 5 { 0 } else { components })?;
            }
            image.alpha_bits = if bits == 16 { 16 } else { 8 };
            image.alpha = Some(alpha);
            image.validate()?;
        }
        Ok(image)
    }

    /// The colour table: all red values, then green and blue, with 16 bits.
    fn palette(&self, bits: u8) -> Result<Vec<u8>> {
        if bits > 8 {
            return Err(unsupported("colour tables for more than 8 bits"));
        }
        let colors = self.numbers(tag::COLOR_MAP)?.ok_or_else(|| err("the colour table is missing"))?;
        let count = 1 << bits;
        if colors.len() < 3 * count {
            return Err(err("the colour table is not complete"));
        }
        // Some programs write values with 8 bits.
        let shift = if colors.iter().all(|value| *value < 256) { 0 } else { 8 };
        Ok((0..count).flat_map(|i| [i, count + i, 2 * count + i]).map(|i| (colors[i] >> shift) as u8).collect())
    }

    /// YCbCr to RGB with the numbers in the file.
    fn to_rgb(&self, data: &mut [u8], bits: u8) -> Result<()> {
        if bits != 8 {
            return Err(unsupported("YCbCr samples without 8 bits"));
        }
        let factors = self.fractions(tag::YCC_COEFFICIENTS)?.unwrap_or_else(|| vec![0.299, 0.587, 0.114]);
        let range = self.fractions(tag::REFERENCE)?.unwrap_or_else(|| vec![0.0, 255.0, 128.0, 255.0, 128.0, 255.0]);
        let (&[red, green, blue], &[black, white, zero_b, most_b, zero_r, most_r]) =
            (factors.as_slice(), range.as_slice())
        else {
            return Err(err("the description of the YCbCr colours is invalid"));
        };
        let valid = green > 0.0 && white > black && most_b > zero_b && most_r > zero_r;
        if !valid || factors.iter().chain(&range).any(|v| !v.is_finite()) {
            return Err(err("the description of the YCbCr colours is invalid"));
        }
        for pixel in data.as_chunks_mut::<3>().0 {
            let [y, b, r] = pixel.map(f64::from);
            let y = (y - black) * 255.0 / (white - black);
            let b = (b - zero_b) * 127.0 / (most_b - zero_b) * (2.0 - 2.0 * blue) + y;
            let r = (r - zero_r) * 127.0 / (most_r - zero_r) * (2.0 - 2.0 * red) + y;
            let g = (y - blue * b - red * r) / green;
            *pixel = [r, g, b].map(|v| v.round().clamp(0.0, 255.0) as u8);
        }
        Ok(())
    }
}

/// Decodes PackBits data (section 9) up to `length` bytes, or as far as they
/// go. Unlike in RunLengthDecode of PDF, 128 has no meaning.
fn unpack_bits(mut data: &[u8], length: usize) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some((&code, rest)) = data.split_first()
        && out.len() < length
    {
        data = rest;
        match (code, rest) {
            (0..=127, _) => {
                let (run, rest) = rest.split_at(rest.len().min(usize::from(code) + 1));
                out.extend_from_slice(run);
                data = rest;
            }
            (129.., [value, rest @ ..]) => {
                out.extend(std::iter::repeat_n(*value, 257 - usize::from(code)));
                data = rest;
            }
            _ => {}
        }
    }
    out
}

/// Undoes the prediction of a row: each sample is the difference to the one
/// before.
fn add_up(row: &mut [u8], samples: usize, bits: u8) {
    if bits == 8 {
        for i in samples..row.len() {
            row[i] = row[i].wrapping_add(row[i - samples]);
        }
    } else {
        for i in samples..row.len() / 2 {
            let sum = read_sample(row, i, 16).wrapping_add(read_sample(row, i - samples, 16));
            write_sample(row, i, 16, sum);
        }
    }
}

/// Gives each pixel its own colour samples. The data have units of `h` x `v`
/// values of Y, and then one of Cb and one of Cr.
fn spread(data: &[u8], width: usize, rows: usize, (h, v): (usize, usize)) -> Vec<u8> {
    let mut out = vec![0; width * rows * 3];
    let across = width.div_ceil(h);
    for (index, unit) in data.chunks_exact(h * v + 2).enumerate() {
        let (left, top) = (index % across * h, index / across * v);
        for (i, value) in unit[..h * v].iter().enumerate() {
            let (x, y) = (left + i % h, top + i / h);
            if x < width && y < rows {
                let at = (y * width + x) * 3;
                out[at..at + 3].copy_from_slice(&[*value, unit[h * v], unit[h * v + 1]]);
            }
        }
    }
    out
}

/// Colours that are mixed with black according to their opacity become the
/// colours themselves. `components` is 0 for CMYK, where they are mixed with
/// white, which is 0 as well.
fn separate(image: &mut Image, alpha: &[u8], components: usize) -> Result<()> {
    if image.bits < 8 || matches!(image.color, ColorSpace::Indexed { .. }) {
        return Err(unsupported("colours with few bits that are mixed according to their opacity"));
    }
    let components = if components == 0 { 4 } else { components };
    let (bits, greatest) = (image.bits, (1u32 << image.bits) - 1);
    let row = row_bytes(image.width, components, bits);
    for (y, line) in image.data.chunks_exact_mut(row).enumerate() {
        for x in 0..image.width as usize {
            let opacity = u32::from(read_sample(alpha, y * image.width as usize + x, bits));
            for i in x * components..(x + 1) * components {
                let value = u32::from(read_sample(line, i, bits));
                let value = (value * greatest + opacity / 2).checked_div(opacity).unwrap_or(0);
                write_sample(line, i, bits, value.min(greatest) as u16);
            }
        }
    }
    Ok(())
}

/// Turns an image upright. The orientation says where its first row and its first
/// column are: 1 is top and left, 2 top and right, 3 bottom and right,
/// 4 bottom and left; 5 to 8 are the same with rows and columns exchanged.
fn turned(image: &Image, orientation: u64) -> Result<Image> {
    let (w, h) = (image.width as usize, image.height as usize);
    let is_exchanged = orientation >= 5;
    let (width, height) = if is_exchanged { (h, w) } else { (w, h) };
    let is_right = matches!(orientation, 2 | 3 | 6 | 7);
    let is_bottom = matches!(orientation, 3 | 4 | 7 | 8);
    // Where a pixel of the new image comes from.
    let source = |x: usize, y: usize| {
        let (x, y) = (if is_right { width - 1 - x } else { x }, if is_bottom { height - 1 - y } else { y });
        if is_exchanged { (y, x) } else { (x, y) }
    };
    let turn = |data: &[u8], components: usize, bits: u8| {
        let (old_row, row) = (row_bytes(w as u32, components, bits), row_bytes(width as u32, components, bits));
        let mut out = vec![0; row * height];
        for (y, line) in out.chunks_exact_mut(row).enumerate() {
            for x in 0..width {
                let (from_x, from_y) = source(x, y);
                for c in 0..components {
                    let value = read_sample(&data[from_y * old_row..], from_x * components + c, bits);
                    write_sample(line, x * components + c, bits, value);
                }
            }
        }
        out
    };
    let mut out = image.clone();
    (out.width, out.height) = (width as u32, height as u32);
    out.data = turn(&image.data, image.color.components(), image.bits);
    out.alpha = image.alpha.as_ref().map(|alpha| turn(alpha, 1, image.alpha_bits));
    out.validate()?;
    Ok(out)
}
