//! TrueType / OpenType (glyf) font parsing: table directory and the tables
//! PDF embedding needs (ISO 32000-2 9.6.3, 9.8, 9.9; ISO/IEC 14496-22).

use crate::cff::{self, Cff};
use crate::cff2;
use crate::glyf;
use crate::glyph_name;
use crate::kerning::Kerning;
use crate::outline::Outline;
use crate::reader::{Reader, font_error, u16_at};
use crate::subset::assemble;
use crate::type1;
use crate::variation::{self, Axis, NamedInstance, Store, Tables};
use crate::vertical::Vertical;
use crate::web_font::{self, Unpacked};
use std::collections::BTreeMap;
use telchar_syntax::{Error, Result};

/// A table record of the table directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableRecord {
    /// Table tag.
    pub tag: [u8; 4],
    /// Offset from the start of the file.
    pub offset: usize,
    /// Length in bytes.
    pub length: usize,
}

/// Embedding permissions from the OS/2 `fsType` field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Permissions {
    /// Raw `fsType`.
    pub fs_type: u16,
}

impl Permissions {
    /// Restricted License embedding (bit 1): the font must not be embedded.
    #[must_use]
    pub fn restricted(&self) -> bool {
        self.fs_type & 0x000F == 0x0002
    }

    /// No subsetting (bit 8): the full font must be embedded.
    #[must_use]
    pub fn no_subsetting(&self) -> bool {
        self.fs_type & 0x0100 != 0
    }

    /// Bitmap embedding only (bit 9): outlines must not be embedded.
    #[must_use]
    pub fn bitmap_only(&self) -> bool {
        self.fs_type & 0x0200 != 0
    }

    /// Whether outlines may be embedded in a document for viewing and printing.
    #[must_use]
    pub fn allows_embedding(&self) -> bool {
        !self.restricted() && !self.bitmap_only()
    }

    /// Whether the font may be embedded in documents that are edited, for
    /// example in forms that are filled in: not if it is only licensed for
    /// previewing and printing.
    #[must_use]
    pub fn allows_editing(&self) -> bool {
        self.allows_embedding() && self.fs_type & 0x000F != 0x0004
    }
}

/// The outline technology of a font program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Outlines {
    /// TrueType outlines (`glyf`/`loca`); embedded as FontFile2 (Table 124).
    TrueType,
    /// CFF outlines, also those converted from CFF2 and Type 1 programs;
    /// embedded as FontFile3 (Table 124). The glyphs can have names or CIDs.
    Cff,
}

/// Font-wide metrics in font units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FontMetrics {
    /// `head.unitsPerEm`.
    pub units_per_em: u16,
    /// `head` bounding box: xMin, yMin, xMax, yMax.
    pub bbox: [i16; 4],
    /// Ascender (OS/2 typo ascender if present, else hhea).
    pub ascent: i16,
    /// Descender, negative (OS/2 typo descender if present, else hhea).
    pub descent: i16,
    /// Line gap.
    pub line_gap: i16,
    /// Cap height (OS/2 v2+, else the height of 'H').
    pub cap_height: i16,
    /// x-height (OS/2 v2+, else the height of 'x').
    pub x_height: i16,
    /// Italic angle in degrees (`post`).
    pub italic_angle: f64,
    /// Whether the font is monospaced (`post.isFixedPitch`).
    pub fixed_pitch: bool,
    /// Weight class 1-1000 (OS/2), 400 when absent.
    pub weight: u16,
    /// Italic flag from `head.macStyle` or OS/2 `fsSelection`.
    pub italic: bool,
    /// Whether the PANOSE classification says the font has serifs, if known.
    pub serif: Option<bool>,
}

/// A parsed font.
#[derive(Debug, Clone)]
pub struct Font {
    data: Vec<u8>,
    tables: BTreeMap<[u8; 4], TableRecord>,
    num_glyphs: u16,
    long_loca: bool,
    advances: Vec<u16>,
    cmap: BTreeMap<u32, u16>,
    metrics: FontMetrics,
    postscript_name: Option<String>,
    family_name: Option<String>,
    permissions: Permissions,
    kerning: Kerning,
    vertical_kerning: Kerning,
    outlines: Outlines,
    vertical: Vertical,
    /// The encoding of a CFF or Type 1 program that is no OpenType font.
    encoding: BTreeMap<u8, u16>,
    axes: Vec<Axis>,
    instances: Vec<NamedInstance>,
    /// Where an instance of a variable font is, from -1 to 1 for each axis.
    /// Empty for the default instance.
    coordinates: Vec<f64>,
}

/// Tables that only variable fonts have, or that no longer apply.
const VARIATION_TABLES: [&[u8; 4]; 10] =
    [b"CFF2", b"DSIG", b"HVAR", b"MVAR", b"STAT", b"VVAR", b"avar", b"cvar", b"fvar", b"gvar"];

/// Letters that show the height of capitals.
const CAPITALS: &str = "HIEBXT";

/// The characters of Mac OS Roman from 128.
const MAC_ROMAN: &str = "ÄÅÇÉÑÖÜáàâäãåçéèêëíìîïñóòôöõúùûü†°¢£§•¶ß®©™\
    ´¨≠ÆØ∞±≤≥¥µ∂∑∏π∫ªºΩæø¿¡¬√ƒ≈∆«»…\u{A0}ÀÃÕŒœ–—“”‘’\
    ÷◊ÿŸ⁄€‹›ﬁﬂ‡·‚„‰ÂÊÁËÈÍÎÏÌÓÔ\u{F8FF}ÒÚÛÙıˆ˜¯˘˙˚¸˝˛ˇ";

impl FontMetrics {
    fn unknown() -> Self {
        Self {
            units_per_em: 1000,
            bbox: [0; 4],
            ascent: 0,
            descent: 0,
            line_gap: 0,
            cap_height: 0,
            x_height: 0,
            italic_angle: 0.0,
            fixed_pitch: false,
            weight: 400,
            italic: false,
            serif: None,
        }
    }
}

impl Font {
    /// Parses a font program: TrueType or OpenType (sfnt version 0x00010000,
    /// 'true' or 'OTTO'), CFF, Type 1 (PFB or PFA), or a web font (WOFF or
    /// WOFF2), which is unpacked.
    ///
    /// Variable fonts have the default values of their axes; see
    /// [`Font::instance`] for others.
    /// Font collections ('ttcf') need an index via [`Font::from_collection`].
    pub fn parse(data: impl Into<Vec<u8>>) -> Result<Self> {
        let mut data = data.into();
        match web_font::unpack(&data, None)? {
            Some(Unpacked::Font(font)) => data = font,
            Some(Unpacked::Collection) => return Err(font_error("font collection: use Font::from_collection")),
            None => {}
        }
        if type1::is_type1(&data) {
            let converted = type1::convert(&data)?;
            return Self::from_cff(converted.cff, Some(converted.encoding));
        }
        // Version 1 of the Compact Font Format.
        if data.starts_with(&[1, 0]) {
            return Self::from_cff(data, None);
        }
        let mut r = Reader::new(&data);
        let version = r.u32()?;
        match version {
            0x0001_0000 | 0x7472_7565 | 0x4F54_544F => {}
            0x7474_6366 => return Err(font_error("font collection: use Font::from_collection")),
            _ => return Err(font_error("not a font in a known format")),
        }
        Self::parse_at(data, 0)
    }

    /// A CFF program without the tables of an OpenType font.
    fn from_cff(data: Vec<u8>, encoding: Option<BTreeMap<u8, u16>>) -> Result<Self> {
        let cff = Cff::parse(&data)?;
        let facts = cff.facts()?;
        let units = (1.0 / cff.matrix(0)[0]).round();
        if !(16.0..=16384.0).contains(&units) {
            return Err(font_error("the FontMatrix shall correspond to 16 to 16384 units per em"));
        }
        let num_glyphs = cff.num_glyphs();
        // Damaged glyphs have no width, and are errors when they are used.
        let widths: Vec<_> = (0..num_glyphs).map(|g| cff.width(g)).collect();
        if let Some(Err(error)) = widths.first().filter(|_| widths.iter().all(Result::is_err)) {
            return Err(error.clone());
        }
        let advances =
            widths.iter().map(|w| w.as_ref().map_or(0.0, |w| w.round().clamp(0.0, 65535.0)) as u16).collect();
        let mut cmap = BTreeMap::new();
        for (glyph, name) in (0u16..).zip(cff.glyph_names()?.unwrap_or_default()) {
            // Names with a full stop are for variants.
            if glyph != 0
                && !name.contains('.')
                && let Some(c) = glyph_name::character(&name)
            {
                cmap.entry(u32::from(c)).or_insert(glyph);
            }
        }
        // Characters that look like the ones with the names.
        for (from, to) in [(' ', 0xA0), ('-', 0xAD), ('\u{2206}', 0x394), ('\u{2126}', 0x3A9), ('\u{B5}', 0x3BC)] {
            if let Some(&glyph) = cmap.get(&u32::from(from)) {
                cmap.entry(to).or_insert(glyph);
            }
        }
        let encoding = match encoding {
            Some(encoding) => encoding,
            None => cff.encoding()?,
        };
        let bbox = match facts.bbox.filter(|b| b[0] < b[2] && b[1] < b[3]) {
            Some(bbox) => bbox,
            None => {
                let mut all: Option<[f64; 4]> = None;
                for glyph in 0..num_glyphs {
                    if let Ok(Some(b)) = cff.glyph_bbox(glyph) {
                        let a = all.unwrap_or(b);
                        all = Some([a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]);
                    }
                }
                all.unwrap_or_default()
            }
        };
        let weight = facts.weight.as_deref().unwrap_or_default().to_ascii_lowercase();
        let weights = [("thin", 100), ("light", 300), ("medium", 500), ("semi", 600), ("demi", 600), ("bold", 700)];
        let weight = weights.iter().find(|(name, _)| weight.contains(name)).map_or(400, |w| w.1);
        let length = data.len();
        let mut font = Self {
            tables: BTreeMap::from([(*b"CFF ", TableRecord { tag: *b"CFF ", offset: 0, length })]),
            num_glyphs,
            advances,
            cmap,
            encoding,
            postscript_name: Some(facts.name.clone()).filter(|n| !n.is_empty()),
            family_name: facts.family.clone(),
            metrics: FontMetrics {
                units_per_em: units as u16,
                bbox: [bbox[0].floor(), bbox[1].floor(), bbox[2].ceil(), bbox[3].ceil()].map(|v| v as i16),
                italic_angle: facts.italic_angle,
                italic: facts.italic_angle != 0.0,
                fixed_pitch: facts.fixed_pitch,
                weight,
                ..FontMetrics::unknown()
            },
            ..Self::empty(Outlines::Cff)
        };
        font.data = data;
        // Such fonts have no line metrics: letters with ascenders and
        // descenders show them.
        let bbox = |c: char| font.glyph_bbox(font.glyph_index(c)?).ok()?;
        let height = |c: char| bbox(c).map(|b| b[3]);
        let ascent = height('d').unwrap_or(font.metrics.bbox[3]);
        let descent = bbox('p').map_or(font.metrics.bbox[1].min(0), |b| b[1]);
        let cap_height = CAPITALS.chars().find_map(height).unwrap_or(ascent);
        let x_height = height('x').unwrap_or(0);
        font.metrics = FontMetrics { ascent, descent, cap_height, x_height, ..font.metrics };
        Ok(font)
    }

    fn empty(outlines: Outlines) -> Self {
        Self {
            data: Vec::new(),
            tables: BTreeMap::new(),
            num_glyphs: 0,
            long_loca: false,
            advances: Vec::new(),
            cmap: BTreeMap::new(),
            metrics: FontMetrics::unknown(),
            postscript_name: None,
            family_name: None,
            permissions: Permissions { fs_type: 0 },
            kerning: Kerning::default(),
            vertical_kerning: Kerning::default(),
            outlines,
            vertical: Vertical::default(),
            encoding: BTreeMap::new(),
            axes: Vec::new(),
            instances: Vec::new(),
            coordinates: Vec::new(),
        }
    }

    /// The axes of a variable font; none for other fonts and for instances.
    #[must_use]
    pub fn axes(&self) -> &[Axis] {
        &self.axes
    }

    /// The instances of a variable font that have names.
    #[must_use]
    pub fn named_instances(&self) -> &[NamedInstance] {
        &self.instances
    }

    /// The font with fixed outlines and metrics that a variable font has for
    /// the given values of axes, such as `(*b"wght", 650.0)`. Axes that are
    /// not given have their default values. PDF does not know variable fonts
    /// (9.9), so every instance is embedded as a font of its own.
    ///
    /// Unknown axes and values outside of the range of an axis are errors.
    pub fn instance(&self, values: &[([u8; 4], f64)]) -> Result<Self> {
        if self.axes.is_empty() {
            return Err(font_error("the font is not variable"));
        }
        let mut chosen: Vec<f64> = self.axes.iter().map(|a| a.default).collect();
        for (tag, value) in values {
            let shown = String::from_utf8_lossy(tag);
            let Some(i) = self.axes.iter().position(|a| a.tag == *tag) else {
                return Err(font_error(format!("the font has no axis {shown}")));
            };
            let axis = &self.axes[i];
            if !(axis.min..=axis.max).contains(value) {
                let range = format!("{} to {}", axis.min, axis.max);
                return Err(font_error(format!("the axis {shown} has values from {range}, not {value}")));
            }
            chosen[i] = *value;
        }
        let coordinates = variation::normalize(&self.axes, self.table(b"avar"), &chosen)?;
        let mut tables = self.all_tables();
        variation::apply(&mut tables, &self.axes, &chosen, &coordinates)?;
        if let Some(data) = tables.get(b"CFF2") {
            tables.insert(*b"CFF ", self.convert_cff2(&tables, data, &coordinates)?);
        }
        tables.retain(|tag, _| !VARIATION_TABLES.contains(&tag));
        let mut font = Self::parse_with(assemble(&tables.into_iter().collect::<Vec<_>>()), 0, coordinates)?;
        // The scheme of Adobe Technical Note #5902.
        let mut name = self.variation_prefix();
        for (axis, value) in self.axes.iter().zip(chosen).filter(|(axis, value)| axis.default != *value) {
            let value = format!("{value:.3}");
            let value = value.trim_end_matches('0').trim_end_matches('.');
            name.push_str(&format!("_{value}{}", String::from_utf8_lossy(&axis.tag).trim_end()));
        }
        font.postscript_name = Some(name);
        Ok(font)
    }

    fn variation_prefix(&self) -> String {
        let names = self.names(&[25]);
        let prefix =
            names.get(&25).cloned().or_else(|| self.postscript_name.clone()).or_else(|| self.family_name.clone());
        prefix.unwrap_or_else(|| "Font".to_owned()).chars().filter(char::is_ascii_alphanumeric).collect()
    }

    fn all_tables(&self) -> Tables {
        self.tables.keys().filter_map(|tag| Some((*tag, self.table(tag)?.to_vec()))).collect()
    }

    fn convert_cff2(&self, tables: &Tables, data: &[u8], coordinates: &[f64]) -> Result<Vec<u8>> {
        let advances = tables.get(b"hhea").zip(tables.get(b"hmtx"));
        let advances = advances.ok_or_else(|| font_error("metrics are missing"))?;
        let advances = variation::advances(advances.0, advances.1, self.num_glyphs)?;
        cff2::convert(data, coordinates, "Instance", self.metrics.units_per_em, &advances)
    }

    /// Whether a file has several fonts, which [`Font::from_collection`] reads.
    #[must_use]
    pub fn is_collection(data: &[u8]) -> bool {
        data.starts_with(b"ttcf") || data.starts_with(b"wOF2ttcf")
    }

    /// Parses font `index` of a TrueType collection ('ttcf'), also as WOFF2.
    pub fn from_collection(data: impl Into<Vec<u8>>, index: usize) -> Result<Self> {
        let data = data.into();
        if data.starts_with(b"wOF2ttcf")
            && let Some(Unpacked::Font(font)) = web_font::unpack(&data, Some(index))?
        {
            return Self::parse_at(font, 0);
        }
        let mut r = Reader::new(&data);
        if r.u32()? != 0x7474_6366 {
            return Err(font_error("not a font collection"));
        }
        r.skip(4)?;
        let count = r.u32()? as usize;
        if index >= count {
            return Err(font_error("collection index out of range"));
        }
        r.skip(index * 4)?;
        let offset = r.u32()? as usize;
        Self::parse_at(data, offset)
    }

    fn parse_at(data: Vec<u8>, start: usize) -> Result<Self> {
        Self::parse_with(data, start, Vec::new())
    }

    /// `coordinates` are those of an instance.
    fn parse_with(data: Vec<u8>, start: usize, coordinates: Vec<f64>) -> Result<Self> {
        let mut r = Reader::at(&data, start);
        let _version = r.u32()?;
        let num_tables = r.u16()?;
        r.skip(6)?;
        let mut tables = BTreeMap::new();
        for _ in 0..num_tables {
            let tag: [u8; 4] = r.bytes(4)?.try_into().map_err(|_| font_error("tag"))?;
            let _checksum = r.u32()?;
            let offset = r.u32()? as usize;
            let length = r.u32()? as usize;
            if offset.checked_add(length).is_none_or(|end| end > data.len()) {
                return Err(font_error(format!("table {} extends beyond the file", String::from_utf8_lossy(&tag))));
            }
            tables.insert(tag, TableRecord { tag, offset, length });
        }
        // cmap is optional: embedded CIDFontType2 programs need not have one (Table 124).
        for required in [b"head", b"hhea", b"maxp", b"hmtx"] {
            if !tables.contains_key(required) {
                return Err(font_error(format!("required table '{}' is missing", String::from_utf8_lossy(required))));
            }
        }
        let outlines = if tables.contains_key(b"glyf") && tables.contains_key(b"loca") {
            Outlines::TrueType
        } else if let Some(t) = tables.get(b"CFF ") {
            cff::inspect(&data[t.offset..t.offset + t.length])?;
            Outlines::Cff
        } else if tables.contains_key(b"CFF2") {
            // Continue with a font that also has the outlines of the default
            // instance as a table that PDF knows.
            let mut font = Self { data, tables, ..Self::empty(Outlines::Cff) };
            font.read_head_maxp_hhea()?;
            let axes = font.table(b"fvar").map(variation::axes).transpose()?.map_or(0, |a| a.0.len());
            let mut all = font.all_tables();
            let outlines = font.convert_cff2(&all, font.required(b"CFF2")?, &vec![0.0; axes])?;
            all.insert(*b"CFF ", outlines);
            return Self::parse_with(assemble(&all.into_iter().collect::<Vec<_>>()), 0, coordinates);
        } else if tables.contains_key(b"CBDT") && tables.contains_key(b"CBLC") {
            // Only pictures: the outlines are empty.
            let mut font = Self { data, tables, ..Self::empty(Outlines::TrueType) };
            font.read_head_maxp_hhea()?;
            let mut all = font.all_tables();
            all.insert(*b"glyf", Vec::new());
            let size = if font.long_loca { 4 } else { 2 };
            all.insert(*b"loca", vec![0; (usize::from(font.num_glyphs) + 1) * size]);
            return Self::parse_with(assemble(&all.into_iter().collect::<Vec<_>>()), 0, coordinates);
        } else {
            return Err(font_error("font has neither glyf/loca nor CFF outlines"));
        };
        let mut font = Self { data, tables, coordinates, ..Self::empty(outlines) };
        font.read_head_maxp_hhea()?;
        font.read_hmtx()?;
        font.read_cmap()?;
        font.read_os2_post()?;
        font.read_name()?;
        font.read_axes()?;
        let store = font.layout_variations();
        font.kerning = Kerning::load(font.table(b"GPOS"), font.table(b"kern"), &store);
        font.vertical_kerning = Kerning::load_vertical(font.table(b"GPOS"), &store);
        font.vertical = Vertical::load(|tag| font.table(tag), font.num_glyphs);
        Ok(font)
    }

    fn read_axes(&mut self) -> Result<()> {
        let Some(fvar) = self.table(b"fvar") else { return Ok(()) };
        let (mut axes, mut instances) = variation::axes(fvar)?;
        let ids: Vec<u16> = axes.iter().map(|a| a.name_id).chain(instances.iter().map(|i| i.name_id)).collect();
        let names = self.names(&ids);
        axes.iter_mut().for_each(|a| a.name = names.get(&a.name_id).cloned());
        instances.iter_mut().for_each(|i| i.name = names.get(&i.name_id).cloned());
        (self.axes, self.instances) = (axes, instances);
        Ok(())
    }

    /// The variations of the layout tables for the coordinates of an
    /// instance. Damaged ones are ignored like the tables themselves.
    pub(crate) fn layout_variations(&self) -> Store {
        let store = self.table(b"GDEF").filter(|_| !self.coordinates.is_empty()).and_then(|gdef| {
            let mut r = Reader::new(gdef);
            let at = if r.u32().ok()? < 0x0001_0003 { 0 } else { Reader::at(gdef, 14).u32().ok()? as usize };
            (at != 0).then(|| Store::parse(gdef, at, &self.coordinates).ok()).flatten()
        });
        store.unwrap_or_default()
    }

    /// The raw table bytes for `tag`, if present.
    #[must_use]
    pub fn table(&self, tag: &[u8; 4]) -> Option<&[u8]> {
        let t = self.tables.get(tag)?;
        self.data.get(t.offset..t.offset + t.length)
    }

    fn required(&self, tag: &[u8; 4]) -> Result<&[u8]> {
        self.table(tag).ok_or_else(|| font_error(format!("table '{}' is missing", String::from_utf8_lossy(tag))))
    }

    /// The table directory.
    pub fn tables(&self) -> impl Iterator<Item = &TableRecord> {
        self.tables.values()
    }

    fn read_head_maxp_hhea(&mut self) -> Result<()> {
        let head = self.required(b"head")?.to_vec();
        let mut r = Reader::new(&head);
        r.skip(12)?;
        if r.u32()? != 0x5F0F_3CF5 {
            return Err(font_error("head table has a wrong magic number"));
        }
        r.skip(2)?; // flags
        let upm = r.u16()?;
        if !(16..=16384).contains(&upm) {
            return Err(font_error("unitsPerEm shall be between 16 and 16384"));
        }
        r.skip(16)?; // created, modified
        let bbox = [r.i16()?, r.i16()?, r.i16()?, r.i16()?];
        let mac_style = r.u16()?;
        r.skip(4)?; // lowestRecPPEM, fontDirectionHint
        let loca_format = r.i16()?;
        self.long_loca = match loca_format {
            0 => false,
            1 => true,
            _ => return Err(font_error("invalid indexToLocFormat")),
        };
        self.metrics.units_per_em = upm;
        self.metrics.bbox = bbox;
        self.metrics.italic = mac_style & 0x0002 != 0;

        self.num_glyphs = u16_at(self.required(b"maxp")?, 4)?;
        if self.num_glyphs == 0 {
            return Err(font_error("font has no glyphs"));
        }

        let hhea = self.required(b"hhea")?.to_vec();
        let mut r = Reader::new(&hhea);
        r.skip(4)?;
        self.metrics.ascent = r.i16()?;
        self.metrics.descent = r.i16()?;
        self.metrics.line_gap = r.i16()?;
        Ok(())
    }

    fn read_hmtx(&mut self) -> Result<()> {
        let hhea = self.required(b"hhea")?;
        let num_h = usize::from(u16_at(hhea, 34)?);
        if num_h == 0 || num_h > usize::from(self.num_glyphs) {
            return Err(font_error("numberOfHMetrics out of range"));
        }
        let hmtx = self.required(b"hmtx")?;
        let mut r = Reader::new(hmtx);
        let mut advances = Vec::with_capacity(usize::from(self.num_glyphs));
        for _ in 0..num_h {
            advances.push(r.u16()?);
            r.skip(2)?;
        }
        // Glyphs after numberOfHMetrics repeat the last advance width.
        let last = advances.last().copied().unwrap_or(0);
        advances.resize(usize::from(self.num_glyphs), last);
        self.advances = advances;
        Ok(())
    }

    fn read_cmap(&mut self) -> Result<()> {
        let Some(cmap) = self.table(b"cmap") else { return Ok(()) };
        let mut r = Reader::new(cmap);
        r.skip(2)?;
        let count = r.u16()?;
        // Prefer full Unicode (3,10 / 0,4+), then BMP (3,1 / 0,3 and lower), then symbol (3,0).
        let mut best: Option<(u8, usize)> = None;
        for _ in 0..count {
            let platform = r.u16()?;
            let encoding = r.u16()?;
            let offset = r.u32()? as usize;
            let rank = match (platform, encoding) {
                (3, 10) | (0, 4) | (0, 6) => 4,
                (0, 3) | (3, 1) => 3,
                (0, 0..=2) => 2,
                (3, 0) => 1,
                _ => 0,
            };
            if rank > 0 && best.is_none_or(|(b, _)| rank > b) {
                best = Some((rank, offset));
            }
        }
        let Some((rank, offset)) = best else {
            return Err(font_error("no Unicode or symbol cmap subtable"));
        };
        let sub = cmap.get(offset..).ok_or_else(|| font_error("cmap subtable offset"))?;
        let mut map = parse_cmap_subtable(sub, &mut self.limit_glyphs())?;
        if rank == 1 {
            // Symbol fonts map U+F000..U+F0FF; also expose them at 0x00..0xFF.
            let extra: Vec<(u32, u16)> =
                map.iter().filter(|(c, _)| (0xF000..=0xF0FF).contains(*c)).map(|(c, g)| (c - 0xF000, *g)).collect();
            map.extend(extra);
        }
        self.cmap = map;
        Ok(())
    }

    fn limit_glyphs(&self) -> impl FnMut(u16) -> bool + use<> {
        let n = self.num_glyphs;
        move |g| g < n
    }

    fn read_os2_post(&mut self) -> Result<()> {
        if let Some(os2) = self.table(b"OS/2").map(<[u8]>::to_vec) {
            let os2 = os2.as_slice();
            let mut r = Reader::new(os2);
            let version = r.u16()?;
            r.skip(2)?; // xAvgCharWidth
            self.metrics.weight = r.u16()?;
            r.skip(2)?; // usWidthClass
            self.permissions = Permissions { fs_type: r.u16()? };
            r.skip(22)?; // subscript ... yStrikeoutPosition, sFamilyClass
            let panose = r.bytes(10)?;
            if panose[0] == 2 {
                self.metrics.serif = match panose[1] {
                    11..=13 => Some(false),
                    2..=10 => Some(true),
                    _ => None,
                };
            }
            r.skip(16 + 4)?; // ulUnicodeRange1-4, achVendID
            let fs_selection = r.u16()?;
            self.metrics.italic |= fs_selection & 0x0001 != 0;
            r.skip(4)?; // first/last char index
            // The first version of the table can end here.
            if let (Ok(ascender), Ok(descender), Ok(line_gap)) = (r.i16(), r.i16(), r.i16())
                && (fs_selection & 0x0080 != 0 || self.metrics.ascent == 0)
            {
                // USE_TYPO_METRICS, or no hhea values.
                self.metrics.ascent = ascender;
                self.metrics.descent = descender;
                self.metrics.line_gap = line_gap;
            }
            if version >= 2 && os2.len() >= 96 {
                let mut r = Reader::at(os2, 86);
                self.metrics.x_height = r.i16()?;
                self.metrics.cap_height = r.i16()?;
            }
        }
        if let Some(post) = self.table(b"post").map(<[u8]>::to_vec) {
            let mut r = Reader::new(&post);
            r.skip(4)?;
            self.metrics.italic_angle = f64::from(r.i32()?) / 65536.0;
            r.skip(4)?;
            self.metrics.fixed_pitch = r.u32()? != 0;
        }
        if self.metrics.cap_height == 0 {
            self.metrics.cap_height = self.cap_height()?.unwrap_or(self.metrics.ascent);
        }
        if self.metrics.x_height == 0 {
            self.metrics.x_height = self.char_height('x')?.unwrap_or(0);
        }
        Ok(())
    }

    /// The height of a capital letter that is flat at the top.
    fn cap_height(&self) -> Result<Option<i16>> {
        for c in CAPITALS.chars() {
            if let Some(height) = self.char_height(c)? {
                return Ok(Some(height));
            }
        }
        Ok(None)
    }

    fn char_height(&self, c: char) -> Result<Option<i16>> {
        let Some(g) = self.glyph_index(c) else { return Ok(None) };
        Ok(self.glyph_bbox(g)?.map(|b| b[3]))
    }

    fn read_name(&mut self) -> Result<()> {
        let names = self.names(&[1, 6, 16]);
        self.postscript_name = names.get(&6).cloned();
        self.family_name = names.get(&16).or_else(|| names.get(&1)).cloned();
        Ok(())
    }

    /// The strings of the table `name` with the given identifiers. Damaged
    /// tables have only those before the damage.
    fn names(&self, ids: &[u16]) -> BTreeMap<u16, String> {
        let mut found: BTreeMap<u16, (u8, String)> = BTreeMap::new();
        let name = self.table(b"name").unwrap_or_default();
        let mut r = Reader::at(name, 2);
        let (Ok(count), Ok(storage)) = (r.u16(), r.u16()) else { return BTreeMap::new() };
        for _ in 0..count {
            let mut record = [0u16; 6];
            if record.iter_mut().try_for_each(|field| r.u16().map(|v| *field = v)).is_err() {
                break;
            }
            let [platform, encoding, language, name_id, length, offset] = record;
            if !ids.contains(&name_id) {
                continue;
            }
            let start = usize::from(storage) + usize::from(offset);
            let Some(bytes) = name.get(start..start + usize::from(length)) else { continue };
            let (rank, text) = match (platform, encoding) {
                // Symbolic fonts have the encoding 0.
                (3, 0 | 1 | 10) | (0, _) => {
                    let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect();
                    // English names are preferred, because they are ASCII.
                    (2 + u8::from(language == 0x409), String::from_utf16_lossy(&units))
                }
                (1, 0) => {
                    let character = |b: u8| MAC_ROMAN.chars().nth(usize::from(b).wrapping_sub(128));
                    (1, bytes.iter().map(|&b| character(b).unwrap_or(char::from(b))).collect())
                }
                _ => continue,
            };
            if found.get(&name_id).is_none_or(|(r, _)| rank > *r) {
                found.insert(name_id, (rank, text));
            }
        }
        found.into_iter().map(|(id, (_, text))| (id, text)).collect()
    }

    /// Number of glyphs (`maxp.numGlyphs`).
    #[must_use]
    pub fn num_glyphs(&self) -> u16 {
        self.num_glyphs
    }

    /// Font-wide metrics.
    #[must_use]
    pub fn metrics(&self) -> &FontMetrics {
        &self.metrics
    }

    /// Embedding permissions (OS/2 `fsType`).
    #[must_use]
    pub fn permissions(&self) -> Permissions {
        self.permissions
    }

    /// The PostScript name (name ID 6), if present.
    #[must_use]
    pub fn postscript_name(&self) -> Option<&str> {
        self.postscript_name.as_deref()
    }

    /// The family name (name ID 16 or 1), if present.
    #[must_use]
    pub fn family_name(&self) -> Option<&str> {
        self.family_name.as_deref()
    }

    /// Whether the glyph data uses 32-bit `loca` offsets.
    #[must_use]
    pub fn long_loca(&self) -> bool {
        self.long_loca
    }

    /// The glyph for a Unicode scalar value (0 = .notdef when unmapped).
    #[must_use]
    pub fn glyph_index(&self, c: char) -> Option<u16> {
        self.cmap.get(&u32::from(c)).copied().filter(|&g| g != 0)
    }

    /// The glyph for a character followed by a variation selector (`cmap`
    /// format 14). `None` if the font has no such form; a text shows the usual
    /// glyph then.
    #[must_use]
    pub fn variant_glyph(&self, c: char, selector: char) -> Option<u16> {
        // Damaged tables are like missing ones.
        let form = variant(self.table(b"cmap")?, c.into(), selector.into()).ok()??;
        form.map_or_else(|| self.glyph_index(c), Some).filter(|&glyph| glyph != 0 && glyph < self.num_glyphs)
    }

    /// The glyph that shows `c` in a text: its own, or for characters that
    /// differ only in how lines are broken, the one that looks the same. Many
    /// fonts have no glyphs for the soft hyphen (U+00AD), which ends lines
    /// within a word, for the non-breaking hyphen (U+2011) and for the
    /// no-break space (U+00A0).
    #[must_use]
    pub fn text_glyph(&self, c: char) -> Option<u16> {
        self.glyph_index(c).or_else(|| match c {
            '\u{A0}' => self.glyph_index(' '),
            '\u{AD}' | '\u{2010}' | '\u{2011}' => self.glyph_index('\u{2010}').or_else(|| self.glyph_index('-')),
            _ => None,
        })
    }

    /// The character map: Unicode scalar value to glyph index.
    #[must_use]
    pub fn cmap(&self) -> &BTreeMap<u32, u16> {
        &self.cmap
    }

    /// Advance width of a glyph in font units.
    #[must_use]
    pub fn advance(&self, glyph: u16) -> u16 {
        self.advances.get(usize::from(glyph)).copied().unwrap_or(0)
    }

    /// The outline technology.
    #[must_use]
    pub fn outlines(&self) -> Outlines {
        self.outlines
    }

    /// Glyph data range in the `glyf` table.
    pub fn glyph_range(&self, glyph: u16) -> Result<std::ops::Range<usize>> {
        if self.outlines != Outlines::TrueType {
            return Err(Error::unsupported("9.9", "glyph data access requires TrueType outlines"));
        }
        let loca = self.required(b"loca")?;
        let g = usize::from(glyph);
        let (start, end) = if self.long_loca {
            let mut r = Reader::at(loca, g * 4);
            (r.u32()? as usize, r.u32()? as usize)
        } else {
            let mut r = Reader::at(loca, g * 2);
            (usize::from(r.u16()?) * 2, usize::from(r.u16()?) * 2)
        };
        let glyf_len = self.required(b"glyf")?.len();
        if start > end || end > glyf_len {
            return Err(font_error(format!("loca entry of glyph {glyph} is invalid")));
        }
        Ok(start..end)
    }

    /// The raw `glyf` record of a glyph (empty for glyphs without outlines).
    pub fn glyph_data(&self, glyph: u16) -> Result<&[u8]> {
        let range = self.glyph_range(glyph)?;
        Ok(&self.required(b"glyf")?[range])
    }

    /// The glyph's bounding box (xMin, yMin, xMax, yMax), `None` if empty.
    pub fn glyph_bbox(&self, glyph: u16) -> Result<Option<[i16; 4]>> {
        if self.outlines == Outlines::Cff {
            let bbox = Cff::parse(self.required(b"CFF ")?)?.glyph_bbox(glyph)?;
            return Ok(bbox.map(|[l, b, r, t]| [l.floor() as i16, b.floor() as i16, r.ceil() as i16, t.ceil() as i16]));
        }
        let data = self.glyph_data(glyph)?;
        if data.is_empty() {
            return Ok(None);
        }
        let mut r = Reader::new(data);
        r.skip(2)?;
        Ok(Some([r.i16()?, r.i16()?, r.i16()?, r.i16()?]))
    }

    /// The outline of a glyph in font units.
    pub fn outline(&self, glyph: u16) -> Result<Outline> {
        match self.outlines {
            Outlines::TrueType => glyf::outline(glyph, &|g| self.glyph_data(g)),
            Outlines::Cff => Cff::parse(self.required(b"CFF ")?)?.outline(glyph),
        }
    }

    /// The glyph that a CFF or Type 1 program has for a code of its own
    /// encoding. OpenType fonts have none.
    #[must_use]
    pub fn encoded_glyph(&self, code: u8) -> Option<u16> {
        self.encoding.get(&code).copied()
    }

    /// The glyph with a name, such as `A.sc`. Only CFF and Type 1 outlines
    /// have such names.
    pub fn glyph_named(&self, name: &str) -> Result<Option<u16>> {
        if self.outlines != Outlines::Cff {
            return Ok(None);
        }
        let names = Cff::parse(self.required(b"CFF ")?)?.glyph_names()?.unwrap_or_default();
        Ok(names.iter().position(|n| n == name).map(|g| g as u16))
    }

    /// Adds the kerning pairs of a file with Adobe Font Metrics (AFM), which
    /// Type 1 fonts have instead of tables. Returns how many apply.
    pub fn add_afm_kerning(&mut self, afm: &str) -> Result<usize> {
        let names = match self.outlines {
            Outlines::Cff => Cff::parse(self.required(b"CFF ")?)?.glyph_names()?,
            Outlines::TrueType => None,
        };
        let names = names.ok_or_else(|| font_error("the glyphs of the font have no names"))?;
        let glyphs: BTreeMap<&str, u16> = names.iter().map(String::as_str).zip(0u16..).collect();
        let pairs: Vec<((u16, u16), i16)> = afm
            .lines()
            .filter_map(|line| {
                let mut words = line.split_ascii_whitespace();
                let vertical = match words.next()? {
                    "KPX" => false,
                    "KP" => true,
                    _ => return None,
                };
                let pair = (*glyphs.get(words.next()?)?, *glyphs.get(words.next()?)?);
                let value: f64 = words.next()?.parse().ok()?;
                // `KP` also has a vertical movement, which is always 0 for
                // horizontal writing.
                let value = value * f64::from(self.metrics.units_per_em) / 1000.0;
                (!vertical || words.next().is_some()).then_some((pair, value.round() as i16))
            })
            .collect();
        let count = pairs.len();
        self.kerning.add_pairs(pairs);
        Ok(count)
    }

    /// Components referenced by a composite glyph (empty for simple glyphs).
    pub fn glyph_components(&self, glyph: u16) -> Result<Vec<u16>> {
        if self.outlines != Outlines::TrueType {
            return Ok(Vec::new());
        }
        let out = components(self.glyph_data(glyph)?)?;
        match out.iter().find(|&&component| component >= self.num_glyphs) {
            Some(component) => Err(font_error(format!("glyph {glyph} references missing glyph {component}"))),
            None => Ok(out),
        }
    }

    /// Advance of `text` in font units, using the cmap and `hmtx` only (no
    /// kerning or shaping). Unmapped characters use the .notdef advance.
    #[must_use]
    pub fn text_advance(&self, text: &str) -> u64 {
        text.chars().map(|c| u64::from(self.advance(self.glyph_index(c).unwrap_or(0)))).sum()
    }

    /// Pair kerning adjustment for (`left`, `right`) in font units, from the
    /// GPOS `kern` feature or the legacy `kern` table; 0 when none.
    #[must_use]
    pub fn kerning(&self, left: u16, right: u16) -> i16 {
        self.kerning.pair(left, right)
    }

    /// The kerning without that of the table GPOS.
    pub(crate) fn older_kerning(&self) -> std::borrow::Cow<'_, Kerning> {
        if self.kerning.is_from_positions() {
            return std::borrow::Cow::Owned(Kerning::load(None, self.table(b"kern"), &Store::default()));
        }
        std::borrow::Cow::Borrowed(&self.kerning)
    }

    /// Pair kerning adjustment for vertical writing, from the GPOS feature
    /// `vkrn`: how much further (or less, if negative) the second glyph is
    /// below the first; 0 when none.
    #[must_use]
    pub fn vertical_kerning(&self, above: u16, below: u16) -> i16 {
        self.vertical_kerning.pair(above, below)
    }

    /// Where an instance of a variable font is on its axes, from -1 to 1.
    pub(crate) fn coordinates(&self) -> &[f64] {
        &self.coordinates
    }

    /// The width of vertical stems in font units: what a CFF or Type 1
    /// program states, otherwise measured at a letter with a straight stem.
    /// `None` if the font has no such letter.
    #[must_use]
    pub fn stem_width(&self) -> Option<f64> {
        let cff = self.table(b"CFF ").and_then(|t| Cff::parse(t).ok());
        if let Some(width) = cff.and_then(|cff| cff.stem_width()) {
            return Some(width);
        }
        "lI1|HTıiדاㅣ丨".chars().find_map(|c| {
            let outline = self.outline(self.glyph_index(c)?).ok()?;
            let [_, bottom, _, top] = outline.bbox()?;
            let spans = outline.spans(bottom + (top - bottom) * 0.45);
            let width = spans.iter().map(|(a, b)| b - a).fold(f64::INFINITY, f64::min);
            // Perpendicular to the stem of an italic letter.
            let width = width * self.metrics.italic_angle.to_radians().cos();
            (width.is_finite() && width > 0.0).then_some(width)
        })
    }

    /// Whether the font has pair kerning data.
    #[must_use]
    pub fn has_kerning(&self) -> bool {
        !self.kerning.is_empty()
    }

    /// Whether the font has metrics for vertical writing (`vmtx`).
    #[must_use]
    pub fn has_vertical_metrics(&self) -> bool {
        self.vertical.has_metrics()
    }

    /// How far vertical text moves down after a glyph, in font units. One em
    /// for fonts without vertical metrics.
    #[must_use]
    pub fn vertical_advance(&self, glyph: u16) -> u16 {
        self.vertical.advance(glyph).unwrap_or(self.metrics.units_per_em)
    }

    /// The height of the origin for vertical writing above the baseline, in
    /// font units: from `VORG`, or from the top side bearing. Fonts without
    /// vertical metrics get the middle of ascender and descender in the
    /// middle of the em.
    pub fn vertical_origin(&self, glyph: u16) -> Result<i16> {
        if let Some(origin) = self.vertical.origin(glyph) {
            return Ok(origin);
        }
        if let Some(bearing) = self.vertical.bearing(glyph)
            && let Some([.., top]) = self.glyph_bbox(glyph)?
        {
            return Ok(top.saturating_add(bearing));
        }
        let m = &self.metrics;
        let origin = (i32::from(m.ascent) + i32::from(m.descent) + i32::from(m.units_per_em)) / 2;
        Ok(origin.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16)
    }

    /// The form of a glyph for vertical writing (feature `vert` of GSUB), for
    /// example of brackets; the same glyph if there is no other.
    #[must_use]
    pub fn vertical_form(&self, glyph: u16) -> u16 {
        self.vertical.form(glyph)
    }

    /// The whole font file.
    #[must_use]
    pub fn data(&self) -> &[u8] {
        &self.data
    }
}

/// Looks for a character with a variation selector in a `cmap` table: `None`
/// if it has no such pair, `Some(None)` for the usual glyph.
fn variant(cmap: &[u8], c: u32, selector: u32) -> Result<Option<Option<u16>>> {
    let count = usize::from(u16_at(cmap, 2)?);
    let is_wanted = |at: &usize| cmap.get(*at..*at + 4) == Some(&[0, 0, 0, 5]);
    let Some(record) = (0..count).map(|i| 4 + i * 8).find(is_wanted) else { return Ok(None) };
    let start = Reader::at(cmap, record + 4).u32()? as usize;
    if u16_at(cmap, start)? != 14 {
        return Ok(None);
    }
    let u24 = |at: usize| {
        Ok::<u32, Error>((u32::from(u16_at(cmap, at)?) << 8) + u32::from(Reader::at(cmap, at + 2).bytes(1)?[0]))
    };
    // All lists are in ascending order. Returns the place of the last entry
    // that does not come after `wanted`.
    let find = |list: usize, size: usize, wanted: u32| -> Result<Option<usize>> {
        let (mut low, mut high) = (0, Reader::at(cmap, list).u32()? as usize);
        while low < high {
            let middle = low + (high - low) / 2;
            if u24(list + 4 + middle * size)? <= wanted { low = middle + 1 } else { high = middle }
        }
        Ok(low.checked_sub(1).map(|i| list + 4 + i * size))
    };
    let Some(record) = find(start + 6, 11, selector)? else { return Ok(None) };
    if u24(record)? != selector {
        return Ok(None);
    }
    let mut offsets = Reader::at(cmap, record + 3);
    let (usual, others) = (offsets.u32()? as usize, offsets.u32()? as usize);
    if usual != 0
        && let Some(range) = find(start + usual, 4, c)?
        && c - u24(range)? <= u32::from(Reader::at(cmap, range + 3).bytes(1)?[0])
    {
        return Ok(Some(None));
    }
    if others != 0
        && let Some(entry) = find(start + others, 5, c)?
        && u24(entry)? == c
    {
        return Ok(Some(Some(u16_at(cmap, entry + 3)?)));
    }
    Ok(None)
}

/// Parses a cmap subtable of format 0, 4, 6 or 12.
pub(crate) fn parse_cmap_subtable(sub: &[u8], valid: &mut impl FnMut(u16) -> bool) -> Result<BTreeMap<u32, u16>> {
    let mut map = BTreeMap::new();
    let mut r = Reader::new(sub);
    let format = r.u16()?;
    // Ranges do not overlap, so a damaged table has more characters than exist.
    let mut characters = 0;
    let mut count = |range: u32| {
        characters += range;
        if characters > 0x11_0000 { Err(font_error("the ranges of a cmap subtable overlap")) } else { Ok(()) }
    };
    match format {
        0 => {
            r.skip(4)?;
            for (c, &g) in r.bytes(256)?.iter().enumerate() {
                if g != 0 && valid(u16::from(g)) {
                    map.insert(c as u32, u16::from(g));
                }
            }
        }
        4 => {
            r.skip(4)?;
            let seg_count = usize::from(r.u16()? / 2);
            r.skip(6)?;
            let ends_at = 14;
            let starts_at = ends_at + seg_count * 2 + 2;
            let deltas_at = starts_at + seg_count * 2;
            let ranges_at = deltas_at + seg_count * 2;
            for s in 0..seg_count {
                let end = u16_at(sub, ends_at + s * 2)?;
                let start = u16_at(sub, starts_at + s * 2)?;
                let delta = u16_at(sub, deltas_at + s * 2)?;
                let range_offset = usize::from(u16_at(sub, ranges_at + s * 2)?);
                if start > end {
                    continue;
                }
                count(u32::from(end - start) + 1)?;
                for c in start..=end {
                    if c == 0xFFFF {
                        break;
                    }
                    let g = if range_offset == 0 {
                        c.wrapping_add(delta)
                    } else {
                        let pos = ranges_at + s * 2 + range_offset + usize::from(c - start) * 2;
                        let g = u16_at(sub, pos)?;
                        if g == 0 { 0 } else { g.wrapping_add(delta) }
                    };
                    if g != 0 && valid(g) {
                        map.insert(u32::from(c), g);
                    }
                }
            }
        }
        6 => {
            r.skip(4)?;
            let first = r.u16()?;
            let count = r.u16()?;
            for i in 0..count {
                let g = r.u16()?;
                if g != 0 && valid(g) {
                    map.insert(u32::from(first) + u32::from(i), g);
                }
            }
        }
        12 => {
            r.skip(10)?;
            let groups = r.u32()?;
            for _ in 0..groups {
                let start = r.u32()?;
                let end = r.u32()?;
                let glyph = r.u32()?;
                if start > end || end > 0x10_FFFF || end - start > 0x10_FFFF {
                    return Err(font_error("invalid cmap format 12 group"));
                }
                count(end - start + 1)?;
                for (i, c) in (start..=end).enumerate() {
                    let Ok(g) = u16::try_from(u64::from(glyph) + i as u64) else { break };
                    if g != 0 && valid(g) {
                        map.insert(c, g);
                    }
                }
            }
        }
        other => return Err(Error::unsupported("9.6.5.4", format!("cmap subtable format {other} is not supported"))),
    }
    Ok(map)
}

/// The glyphs of which a composite glyph consists.
pub(crate) fn components(data: &[u8]) -> Result<Vec<u16>> {
    if data.len() < 10 || i16::from_be_bytes([data[0], data[1]]) >= 0 {
        return Ok(Vec::new());
    }
    const ARG_1_AND_2_ARE_WORDS: u16 = 0x0001;
    const WE_HAVE_A_SCALE: u16 = 0x0008;
    const MORE_COMPONENTS: u16 = 0x0020;
    const WE_HAVE_AN_X_AND_Y_SCALE: u16 = 0x0040;
    const WE_HAVE_A_TWO_BY_TWO: u16 = 0x0080;
    let mut r = Reader::at(data, 10);
    let mut out = Vec::new();
    loop {
        let flags = r.u16()?;
        let component = r.u16()?;
        out.push(component);
        r.skip(if flags & ARG_1_AND_2_ARE_WORDS != 0 { 4 } else { 2 })?;
        if flags & WE_HAVE_A_SCALE != 0 {
            r.skip(2)?;
        } else if flags & WE_HAVE_AN_X_AND_Y_SCALE != 0 {
            r.skip(4)?;
        } else if flags & WE_HAVE_A_TWO_BY_TWO != 0 {
            r.skip(8)?;
        }
        if flags & MORE_COMPONENTS == 0 {
            return Ok(out);
        }
    }
}
