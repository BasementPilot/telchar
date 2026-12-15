//! TrueType / OpenType (glyf) font parsing: table directory and the tables
//! PDF embedding needs (ISO 32000-2 9.6.3, 9.8, 9.9; ISO/IEC 14496-22).

use crate::cff::Cff;
use crate::kerning::Kerning;
use crate::reader::{Reader, font_error, u16_at};
use crate::vertical::Vertical;
use telchar_syntax::{Error, Result};
use std::collections::BTreeMap;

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
pub enum Outlines {
    /// TrueType outlines (`glyf`/`loca`); embedded as FontFile2 (Table 124).
    TrueType,
    /// CFF outlines (`CFF ` table) in an OpenType wrapper; embedded as
    /// FontFile3 (Table 124). The glyphs can have names or CIDs.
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

/// A parsed TrueType or OpenType font.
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
    outlines: Outlines,
    vertical: Vertical,
}

impl Font {
    /// Parses a TrueType or OpenType font program (sfnt version 0x00010000,
    /// 'true' or 'OTTO').
    ///
    /// OpenType fonts with CFF2 outlines are unsupported.
    /// Font collections ('ttcf') need an index via [`Font::from_collection`].
    pub fn parse(data: impl Into<Vec<u8>>) -> Result<Self> {
        let data = data.into();
        let mut r = Reader::new(&data);
        let version = r.u32()?;
        match version {
            0x0001_0000 | 0x7472_7565 | 0x4F54_544F => {}
            0x7474_6366 => return Err(font_error("font collection: use Font::from_collection")),
            _ => return Err(font_error("not a TrueType font")),
        }
        Self::parse_at(data, 0)
    }

    /// Parses font `index` of a TrueType collection ('ttcf').
    pub fn from_collection(data: impl Into<Vec<u8>>, index: usize) -> Result<Self> {
        let data = data.into();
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
            crate::cff::inspect(&data[t.offset..t.offset + t.length])?;
            Outlines::Cff
        } else if tables.contains_key(b"CFF2") {
            return Err(Error::unsupported("9.9", "CFF2 outlines are not supported"));
        } else {
            return Err(font_error("font has neither glyf/loca nor CFF outlines"));
        };
        let mut font = Self {
            data,
            tables,
            num_glyphs: 0,
            long_loca: false,
            advances: Vec::new(),
            cmap: BTreeMap::new(),
            metrics: FontMetrics {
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
            },
            postscript_name: None,
            family_name: None,
            permissions: Permissions { fs_type: 0 },
            kerning: Kerning::default(),
            outlines,
            vertical: Vertical::default(),
        };
        font.read_head_maxp_hhea()?;
        font.read_hmtx()?;
        font.read_cmap()?;
        font.read_os2_post()?;
        font.read_name()?;
        font.kerning = Kerning::load(font.table(b"GPOS"), font.table(b"kern"));
        font.vertical = Vertical::load(|tag| font.table(tag), font.num_glyphs);
        Ok(font)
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
            let typo_ascender = r.i16()?;
            let typo_descender = r.i16()?;
            let typo_line_gap = r.i16()?;
            if fs_selection & 0x0080 != 0 || self.metrics.ascent == 0 {
                // USE_TYPO_METRICS, or no hhea values.
                self.metrics.ascent = typo_ascender;
                self.metrics.descent = typo_descender;
                self.metrics.line_gap = typo_line_gap;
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
            self.metrics.cap_height = self.char_height('H')?.unwrap_or(self.metrics.ascent);
        }
        if self.metrics.x_height == 0 {
            self.metrics.x_height = self.char_height('x')?.unwrap_or(0);
        }
        Ok(())
    }

    fn char_height(&self, c: char) -> Result<Option<i16>> {
        let Some(g) = self.glyph_index(c) else { return Ok(None) };
        Ok(self.glyph_bbox(g)?.map(|b| b[3]))
    }

    fn read_name(&mut self) -> Result<()> {
        let Some(name) = self.table(b"name").map(<[u8]>::to_vec) else { return Ok(()) };
        let name = name.as_slice();
        let mut r = Reader::new(name);
        r.skip(2)?;
        let count = r.u16()?;
        let storage = usize::from(r.u16()?);
        let mut found: BTreeMap<u16, (u8, String)> = BTreeMap::new();
        for _ in 0..count {
            let platform = r.u16()?;
            let encoding = r.u16()?;
            let _language = r.u16()?;
            let name_id = r.u16()?;
            let length = usize::from(r.u16()?);
            let offset = usize::from(r.u16()?);
            if !matches!(name_id, 1 | 6 | 16) {
                continue;
            }
            let Some(bytes) = name.get(storage + offset..storage + offset + length) else { continue };
            let (rank, text) = match (platform, encoding) {
                (3, 1) | (3, 10) | (0, _) => {
                    let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect();
                    (2, String::from_utf16_lossy(&units))
                }
                (1, 0) => (1, bytes.iter().map(|&b| char::from(b)).collect()),
                _ => continue,
            };
            if found.get(&name_id).is_none_or(|(r, _)| rank > *r) {
                found.insert(name_id, (rank, text));
            }
        }
        self.postscript_name = found.get(&6).map(|(_, s)| s.clone());
        self.family_name = found.get(&16).or_else(|| found.get(&1)).map(|(_, s)| s.clone());
        Ok(())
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

    /// Components referenced by a composite glyph (empty for simple glyphs).
    pub fn glyph_components(&self, glyph: u16) -> Result<Vec<u16>> {
        if self.outlines != Outlines::TrueType {
            return Ok(Vec::new());
        }
        let data = self.glyph_data(glyph)?;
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
            if component >= self.num_glyphs {
                return Err(font_error(format!("glyph {glyph} references missing glyph {component}")));
            }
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

/// Parses a cmap subtable of format 0, 4, 6 or 12.
fn parse_cmap_subtable(sub: &[u8], valid: &mut impl FnMut(u16) -> bool) -> Result<BTreeMap<u32, u16>> {
    let mut map = BTreeMap::new();
    let mut r = Reader::new(sub);
    let format = r.u16()?;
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
