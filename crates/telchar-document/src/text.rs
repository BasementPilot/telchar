//! Text: embedded TrueType fonts as Type 0 / CIDFontType2 fonts (ISO 32000-2
//! 9.7), font descriptors (9.8), embedded subsets (9.9), ToUnicode CMaps
//! (9.10.3) and the text operators (9.3, 9.4).

use crate::content::ContentBuilder;
use telchar_filters::flate_stream;
use telchar_fonts::{Font, Outlines, subset};
use telchar_syntax::{Dictionary, Error, ErrorKind, IndirectBody, Name, Object, ObjectId, PdfString, Result, Stream};
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// A font registered with a [`crate::DocumentBuilder`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FontId(pub(crate) usize);

/// Text mapped to glyphs, ready for the text-showing operators.
#[derive(Debug, Clone, PartialEq)]
pub struct ShapedText {
    /// Glyph indices.
    pub glyphs: Vec<u16>,
    /// The 2-byte character codes shown for each glyph. Normally equal to the
    /// glyph index; different when one glyph stands for several characters,
    /// so that every code maps to exactly one Unicode value (14.8.2.6).
    pub codes: Vec<u16>,
    /// Advance of each glyph in glyph space (1/1000 text space units, 9.2.4).
    pub advances: Vec<f64>,
    /// Kerning after each glyph in glyph space units (negative tightens);
    /// shown as `TJ` adjustments.
    pub kerning: Vec<f64>,
}

impl ShapedText {
    /// Total advance in glyph space units (1/1000 em).
    #[must_use]
    pub fn width_units(&self) -> f64 {
        self.advances.iter().sum::<f64>() + self.kerning.iter().sum::<f64>()
    }

    /// Whether any kerning adjustment is non-zero.
    #[must_use]
    pub fn is_kerned(&self) -> bool {
        self.kerning.iter().any(|&k| k != 0.0)
    }

    /// Width in text space units for font size `size`, ignoring character
    /// spacing, word spacing and horizontal scaling (9.4.4).
    #[must_use]
    pub fn width(&self, size: f64) -> f64 {
        self.width_units() * size / 1000.0
    }

    /// The string operand: 2-byte big-endian character codes (9.7.5).
    #[must_use]
    pub fn encoded(&self) -> PdfString {
        PdfString::hex(self.codes.iter().flat_map(|g| g.to_be_bytes()).collect::<Vec<u8>>())
    }
}

/// A font embedded in the document being built.
#[derive(Debug, Clone)]
pub(crate) struct EmbeddedFont {
    pub(crate) font: Font,
    /// The Type 0 font dictionary (reserved when the font is added).
    pub(crate) id: ObjectId,
    /// Used character codes: glyph and the character it represents.
    used: BTreeMap<u16, (u16, char)>,
    /// Codes assigned to further characters of an already used glyph.
    aliases: BTreeMap<(u16, char), u16>,
}

impl EmbeddedFont {
    pub(crate) fn new(font: Font, id: ObjectId) -> Result<Self> {
        if !font.permissions().allows_embedding() {
            return Err(Error::new(
                ErrorKind::InvalidDocument,
                "the font's licence (OS/2 fsType) does not permit embedding (9.9)",
            ));
        }
        Ok(Self { font, id, used: BTreeMap::new(), aliases: BTreeMap::new() })
    }

    fn scale(&self) -> f64 {
        1000.0 / f64::from(self.font.metrics().units_per_em)
    }

    pub(crate) fn glyph_width(&self, glyph: u16) -> f64 {
        round3(f64::from(self.font.advance(glyph)) * self.scale())
    }

    /// The character code for glyph `g` standing for `c`. The glyph index is
    /// used unless it already represents another character (for example
    /// HYPHEN-MINUS and SOFT HYPHEN sharing a glyph, 14.8.2.3); then a code
    /// after the last glyph index is assigned.
    fn code_for(&mut self, g: u16, c: char) -> Result<u16> {
        match self.used.get(&g) {
            Some(&(_, existing)) if existing != c => {}
            _ => {
                self.used.insert(g, (g, c));
                return Ok(g);
            }
        }
        if let Some(&code) = self.aliases.get(&(g, c)) {
            return Ok(code);
        }
        let code = u16::try_from(usize::from(self.font.num_glyphs()) + self.aliases.len())
            .ok()
            .ok_or_else(|| Error::new(ErrorKind::LimitExceeded, "no free character codes left in the font"))?;
        self.aliases.insert((g, c), code);
        self.used.insert(code, (g, c));
        Ok(code)
    }

    /// The used glyphs, without duplicates.
    fn glyphs(&self) -> std::collections::BTreeSet<u16> {
        self.used.values().map(|&(g, _)| g).collect()
    }

    /// Maps `text` to glyphs and records them. Characters the font does not
    /// cover are an error rather than a silent `.notdef`.
    pub(crate) fn shape(&mut self, text: &str, kern: bool) -> Result<ShapedText> {
        let mut glyphs = Vec::with_capacity(text.len());
        let mut codes = Vec::with_capacity(text.len());
        let mut advances = Vec::with_capacity(text.len());
        for c in text.chars() {
            let g = self.font.glyph_index(c).ok_or_else(|| {
                Error::new(
                    ErrorKind::InvalidContent,
                    format!("character U+{:04X} is not in font {}", u32::from(c), self.base_name()),
                )
            })?;
            codes.push(self.code_for(g, c)?);
            glyphs.push(g);
            advances.push(self.glyph_width(g));
        }
        let kerning = self.kerning_for(&glyphs, kern);
        Ok(ShapedText { glyphs, codes, advances, kerning })
    }

    pub(crate) fn kerning_for(&self, glyphs: &[u16], kern: bool) -> Vec<f64> {
        let scale = self.scale();
        (0..glyphs.len())
            .map(|i| match glyphs.get(i + 1) {
                Some(&next) if kern => round3(f64::from(self.font.kerning(glyphs[i], next)) * scale),
                _ => 0.0,
            })
            .collect()
    }

    pub(crate) fn base_name(&self) -> String {
        base_font_name(&self.font)
    }

    /// Six uppercase letters derived from the font name, the glyph set and
    /// `salt` (9.9.2). The builder varies `salt` until tags are unique.
    pub(crate) fn subset_tag(&self, salt: u64) -> String {
        subset_tag(&self.font, &self.glyphs(), salt)
    }

    /// Writes the font program, descriptor, CIDFont, ToUnicode CMap and Type 0
    /// font through `add` and returns the Type 0 font dictionary.
    pub(crate) fn finish(
        &self,
        tag: &str,
        compress: bool,
        mut add: impl FnMut(IndirectBody) -> ObjectId,
    ) -> Result<Dictionary> {
        let stream = |dict: Dictionary, data: &[u8]| -> IndirectBody {
            if compress { flate_stream(dict, data).into() } else { Stream::new(dict, data.to_vec()).into() }
        };
        let used = self.glyphs();
        let cff = self.font.outlines() == Outlines::Cff;
        // CFF programs and fonts that forbid subsetting are embedded whole
        // and therefore carry no subset tag (9.9.2).
        let whole = cff || self.font.permissions().no_subsetting();
        let program = if cff { self.font.data().to_vec() } else { subset(&self.font, &used)? };
        let base = if whole { self.base_name() } else { format!("{tag}+{}", self.base_name()) };
        let base_name = Name::new(base.into_bytes())?;
        // Table 124 / 125: FontFile2 (with Length1) for TrueType outlines,
        // FontFile3 /OpenType (PDF 1.6) for CFF outlines.
        let (file_key, file_dict) = if cff {
            ("FontFile3", Dictionary::new().with("Subtype", Object::name("OpenType")))
        } else {
            ("FontFile2", Dictionary::new().with("Length1", program.len()))
        };
        let font_file = add(stream(file_dict, &program));
        let latin = self.used.values().all(|&(_, c)| is_standard_latin(c));
        let descriptor_id = add(descriptor(&self.font, &base_name, latin).with(file_key, font_file).into());

        // 9.7.4.2: for name-keyed CFF the CIDs are used directly as GIDs;
        // TrueType needs CIDToGIDMap: the identity, or a stream if several
        // CIDs share a glyph.
        let mut cid_font = Dictionary::new()
            .with("Type", Object::name("Font"))
            .with("Subtype", Object::name(if cff { "CIDFontType0" } else { "CIDFontType2" }))
            .with("BaseFont", base_name.clone())
            .with(
                "CIDSystemInfo",
                Dictionary::new()
                    .with("Registry", PdfString::literal(b"Adobe".to_vec()))
                    .with("Ordering", PdfString::literal(b"Identity".to_vec()))
                    .with("Supplement", 0),
            )
            .with("FontDescriptor", descriptor_id)
            .with("DW", crate::geometry::number(self.glyph_width(0)))
            .with("W", self.widths_array(cff));
        if !cff && self.aliases.is_empty() {
            cid_font.set("CIDToGIDMap", Object::name("Identity"));
        } else if !cff {
            let last = self.used.keys().next_back().copied().unwrap_or(0);
            let mut map = vec![0; (usize::from(last) + 1) * 2];
            for (&code, &(g, _)) in &self.used {
                let at = usize::from(code) * 2;
                map[at..at + 2].copy_from_slice(&g.to_be_bytes());
            }
            cid_font.set("CIDToGIDMap", add(stream(Dictionary::new(), &map)));
        }
        let cid_font_id = add(cid_font.into());

        let to_unicode = add(stream(Dictionary::new(), self.to_unicode_cmap().as_bytes()));

        // Identity-H, so that codes are CIDs. CFF has no CIDToGIDMap: there an
        // embedded CMap (9.7.5.3) maps several codes to one CID.
        let encoding = if self.aliases.is_empty() || !cff {
            Object::name("Identity-H")
        } else {
            let dict = Dictionary::new()
                .with("Type", Object::name("CMap"))
                .with("CMapName", Object::name(ENCODING_CMAP))
                .with(
                    "CIDSystemInfo",
                    Dictionary::new()
                        .with("Registry", PdfString::literal(b"Adobe".to_vec()))
                        .with("Ordering", PdfString::literal(b"Identity".to_vec()))
                        .with("Supplement", 0),
                )
                .with("WMode", 0);
            add(stream(dict, self.encoding_cmap().as_bytes())).into()
        };

        Ok(Dictionary::new()
            .with("Type", Object::name("Font"))
            .with("Subtype", Object::name("Type0"))
            .with("BaseFont", base_name)
            .with("Encoding", encoding)
            .with("DescendantFonts", Object::Array(vec![cid_font_id.into()]))
            .with("ToUnicode", to_unicode))
    }

    /// The `W` array (9.7.4.3): runs of consecutive CIDs as `c [w1 ... wn]`.
    /// CIDs are glyph indices for CFF and character codes otherwise.
    fn widths_array(&self, cff: bool) -> Object {
        let cids: BTreeMap<u16, u16> =
            self.used.iter().map(|(&code, &(g, _))| (if cff { g } else { code }, g)).collect();
        let mut out = Vec::new();
        let mut run: Vec<Object> = Vec::new();
        let mut start: Option<u16> = None;
        let mut prev: Option<u16> = None;
        for (cid, g) in cids {
            if prev.is_some_and(|p| p + 1 != cid) {
                if let Some(s) = start {
                    out.push(Object::from(u32::from(s)));
                    out.push(Object::Array(std::mem::take(&mut run)));
                }
                start = None;
            }
            if start.is_none() {
                start = Some(cid);
            }
            run.push(crate::geometry::number(self.glyph_width(g)));
            prev = Some(cid);
        }
        if let Some(s) = start {
            out.push(Object::from(u32::from(s)));
            out.push(Object::Array(run));
        }
        Object::Array(out)
    }

    /// The ToUnicode CMap (9.10.3): 2-byte codes, UTF-16BE values, at most
    /// 100 mappings per `beginbfchar` block (Adobe TN #5014).
    fn to_unicode_cmap(&self) -> String {
        let mut s = String::from(
            "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
             /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
             /CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n\
             1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
        );
        let entries: Vec<(&u16, &(u16, char))> = self.used.iter().collect();
        for chunk in entries.chunks(100) {
            let _ = writeln!(s, "{} beginbfchar", chunk.len());
            for (code, (_, c)) in chunk {
                let utf16: String = c.encode_utf16(&mut [0; 2]).iter().map(|u| format!("{u:04X}")).collect();
                let _ = writeln!(s, "<{code:04X}> <{utf16}>");
            }
            s.push_str("endbfchar\n");
        }
        s.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
        s
    }

    /// The encoding CMap (9.7.5.3, 9.7.5.4) mapping every used code to its CID.
    fn encoding_cmap(&self) -> String {
        let mut s = format!(
            "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
             /CIDSystemInfo 3 dict dup begin\n/Registry (Adobe) def\n/Ordering (Identity) def\n\
             /Supplement 0 def\nend def\n/CMapName /{ENCODING_CMAP} def\n/CMapType 1 def\n/WMode 0 def\n\
             1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
        );
        let entries: Vec<(&u16, &(u16, char))> = self.used.iter().collect();
        for chunk in entries.chunks(100) {
            let _ = writeln!(s, "{} begincidchar", chunk.len());
            for (code, (cid, _)) in chunk {
                let _ = writeln!(s, "<{code:04X}> {cid}");
            }
            s.push_str("endcidchar\n");
        }
        s.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
        s
    }
}

/// Name of the embedded encoding CMap.
const ENCODING_CMAP: &str = "Telchar-Identity-Alias-H";

/// The font descriptor (Table 120) without the font program. `latin` says
/// whether all characters belong to the standard Latin character set.
pub(crate) fn descriptor(font: &Font, name: &Name, latin: bool) -> Dictionary {
    let m = font.metrics();
    let scale = 1000.0 / f64::from(m.units_per_em);
    let s = |v: i16| crate::geometry::number(round3(f64::from(v) * scale));
    let mut flags = 0i64;
    if m.fixed_pitch {
        flags |= 1;
    }
    if m.serif == Some(true) {
        flags |= 2;
    }
    // Symbolic and Nonsymbolic are mutually exclusive (Table 121).
    flags |= if latin { 32 } else { 4 };
    if m.italic || m.italic_angle != 0.0 {
        flags |= 64;
    }
    Dictionary::new()
        .with("Type", Object::name("FontDescriptor"))
        .with("FontName", name.clone())
        .with("Flags", flags)
        .with("FontBBox", Object::Array(m.bbox.iter().map(|&v| s(v)).collect()))
        .with("ItalicAngle", crate::geometry::number(m.italic_angle))
        .with("Ascent", s(m.ascent))
        .with("Descent", s(m.descent.min(0)))
        .with("CapHeight", s(m.cap_height))
        .with("XHeight", s(m.x_height))
        // 0 = unknown stem thickness (Table 120); TrueType has no StemV.
        .with("StemV", 0)
        .with("FontWeight", i64::from(nearest_weight(m.weight)))
}

/// A font name for `BaseFont` without characters that need escapes.
pub(crate) fn base_font_name(font: &Font) -> String {
    let ps = font.postscript_name().unwrap_or("Font");
    // PostScript names are printable ASCII without delimiters or spaces.
    ps.chars().filter(|c| c.is_ascii_graphic() && !"[](){}<>/%".contains(*c)).collect()
}

/// Six uppercase letters derived from the font name, the glyphs and `salt`
/// (9.9.2). The builder varies `salt` until tags are unique.
pub(crate) fn subset_tag(font: &Font, glyphs: &std::collections::BTreeSet<u16>, salt: u64) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ salt.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let mut feed = |b: u8| {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    };
    base_font_name(font).bytes().for_each(&mut feed);
    for g in glyphs {
        g.to_be_bytes().into_iter().for_each(&mut feed);
    }
    (0..6)
        .map(|_| {
            let letter = char::from(b'A' + (h % 26) as u8);
            h /= 26;
            letter
        })
        .collect()
}

pub(crate) fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// FontWeight shall be one of 100, 200, ..., 900 (Table 120).
fn nearest_weight(w: u16) -> u16 {
    (w.clamp(100, 900).saturating_add(50) / 100 * 100).clamp(100, 900)
}

/// Whether `c` belongs to the Standard Latin character set (Annex D.2):
/// printable ASCII, the Latin-1 supplement and the additional characters of
/// the standard, Mac Roman and WinAnsi encodings.
fn is_standard_latin(c: char) -> bool {
    matches!(c,
        ' '..='~' | '\u{A0}'..='\u{FF}' | '\u{131}' | '\u{141}' | '\u{142}' | '\u{152}' | '\u{153}' | '\u{160}'
        | '\u{161}' | '\u{178}' | '\u{17D}' | '\u{17E}' | '\u{192}' | '\u{2C6}' | '\u{2C7}' | '\u{2D8}'..='\u{2DD}'
        | '\u{2013}' | '\u{2014}' | '\u{2018}'..='\u{201A}' | '\u{201C}'..='\u{201E}' | '\u{2020}'..='\u{2022}'
        | '\u{2026}' | '\u{2030}' | '\u{2039}' | '\u{203A}' | '\u{2044}' | '\u{20AC}' | '\u{2122}' | '\u{2212}'
        | '\u{FB01}' | '\u{FB02}')
}

/// Text rendering modes (9.3.6, Table 104).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextRenderingMode {
    /// 0: fill.
    Fill = 0,
    /// 1: stroke.
    Stroke = 1,
    /// 2: fill, then stroke.
    FillStroke = 2,
    /// 3: neither (invisible).
    Invisible = 3,
    /// 4: fill and add to clipping path.
    FillClip = 4,
    /// 5: stroke and add to clipping path.
    StrokeClip = 5,
    /// 6: fill, stroke and add to clipping path.
    FillStrokeClip = 6,
    /// 7: add to clipping path.
    Clip = 7,
}

impl ContentBuilder {
    fn require_text(&mut self, op: &str) {
        if !self.in_text {
            self.fail(format!("'{op}' is only allowed inside a text object (9.4.1)"));
        }
    }

    /// `BT`: begins a text object (9.4.1). Text objects shall not nest.
    pub fn begin_text(&mut self) -> &mut Self {
        if self.in_text {
            self.fail("BT inside a text object (9.4.1)");
        } else if self.in_path() {
            self.fail("BT inside a path object (8.2)");
        } else {
            self.in_text = true;
            self.op(&[], "BT");
        }
        self
    }

    /// `ET`: ends the text object.
    pub fn end_text(&mut self) -> &mut Self {
        if self.in_text && self.marks.last().is_some_and(|m| m.in_text) {
            self.fail("ET inside a marked-content sequence opened after BT (14.6.1)");
        } else if self.in_text {
            self.in_text = false;
            self.op(&[], "ET");
        } else {
            self.fail("ET without BT (9.4.1)");
        }
        self
    }

    /// `Tf`: selects a font resource and size (9.3.1).
    pub fn font(&mut self, font: &Name, size: f64) -> &mut Self {
        self.name(font);
        self.raw(b" ");
        self.op(&[size], "Tf");
        self
    }

    /// `Tc`: character spacing (9.3.2).
    pub fn character_spacing(&mut self, spacing: f64) -> &mut Self {
        self.op(&[spacing], "Tc");
        self
    }

    /// `Tw`: word spacing (9.3.3). It applies only to the single-byte code
    /// 32, so it has no effect with the 2-byte Identity-H encoding used for
    /// embedded fonts; use [`ContentBuilder::show_adjusted`] instead.
    pub fn word_spacing(&mut self, spacing: f64) -> &mut Self {
        self.op(&[spacing], "Tw");
        self
    }

    /// `Tz`: horizontal scaling in percent (9.3.4).
    pub fn horizontal_scaling(&mut self, percent: f64) -> &mut Self {
        self.op(&[percent], "Tz");
        self
    }

    /// `TL`: leading (9.3.5).
    pub fn leading(&mut self, leading: f64) -> &mut Self {
        self.op(&[leading], "TL");
        self
    }

    /// `Tr`: text rendering mode (9.3.6).
    pub fn rendering_mode(&mut self, mode: TextRenderingMode) -> &mut Self {
        self.op(&[f64::from(mode as u8)], "Tr");
        self
    }

    /// `Ts`: text rise (9.3.7).
    pub fn text_rise(&mut self, rise: f64) -> &mut Self {
        self.op(&[rise], "Ts");
        self
    }

    /// `Td`: moves to the start of the next line, offset by (tx, ty) (9.4.2).
    pub fn move_text(&mut self, tx: f64, ty: f64) -> &mut Self {
        self.require_text("Td");
        self.op(&[tx, ty], "Td");
        self
    }

    /// `Tm`: sets the text matrix and text line matrix (9.4.2).
    pub fn text_matrix(&mut self, m: crate::geometry::Matrix) -> &mut Self {
        self.require_text("Tm");
        self.op(&m.to_array(), "Tm");
        self
    }

    /// `T*`: moves to the start of the next line using the leading (9.4.2).
    pub fn next_line(&mut self) -> &mut Self {
        self.require_text("T*");
        self.op(&[], "T*");
        self
    }

    /// Shows shaped text (9.4.3): `Tj`, or `TJ` when the text is kerned
    /// (a kerning value k becomes the TJ number -k).
    pub fn show(&mut self, text: &ShapedText) -> &mut Self {
        if text.is_kerned() {
            let adjust: Vec<f64> = text.kerning.iter().map(|k| -k).collect();
            return self.show_adjusted(text, &adjust);
        }
        self.require_text("Tj");
        self.object(&Object::String(text.encoded()));
        self.raw(b" Tj\n");
        self
    }

    /// `TJ`: shows glyphs with individual position adjustments. `adjust[i]`
    /// (in thousandths of a text space unit, subtracted from the position,
    /// 9.4.3) is applied after glyph `i`.
    pub fn show_adjusted(&mut self, text: &ShapedText, adjust: &[f64]) -> &mut Self {
        self.require_text("TJ");
        let mut items = Vec::new();
        let mut run: Vec<u8> = Vec::new();
        for (i, g) in text.codes.iter().enumerate() {
            run.extend_from_slice(&g.to_be_bytes());
            let a = adjust.get(i).copied().unwrap_or(0.0);
            if a != 0.0 {
                items.push(Object::String(PdfString::hex(std::mem::take(&mut run))));
                items.push(crate::geometry::number(round3(a)));
            }
        }
        if !run.is_empty() {
            items.push(Object::String(PdfString::hex(run)));
        }
        self.object(&Object::Array(items));
        self.raw(b" TJ\n");
        self
    }

    /// Whether a text object is open.
    #[must_use]
    pub fn in_text(&self) -> bool {
        self.in_text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_are_rounded_to_hundreds() {
        assert_eq!(nearest_weight(400), 400);
        assert_eq!(nearest_weight(449), 400);
        assert_eq!(nearest_weight(450), 500);
        assert_eq!(nearest_weight(1), 100);
        assert_eq!(nearest_weight(1000), 900);
    }

    #[test]
    fn standard_latin() {
        assert!("Hello, Wörld! ß € – “quotes”".chars().all(is_standard_latin));
        assert!(!is_standard_latin('Ω'));
        assert!(!is_standard_latin('Ж'));
    }

    #[test]
    fn text_operators_need_text_object() {
        let mut c = ContentBuilder::new();
        c.move_text(1.0, 1.0);
        assert!(c.finish().is_err());
        let mut c = ContentBuilder::new();
        c.begin_text().begin_text();
        assert!(c.finish().is_err());
        let mut c = ContentBuilder::new();
        c.begin_text();
        assert!(c.finish().is_err(), "unclosed text object");
        let mut c = ContentBuilder::new();
        c.end_text();
        assert!(c.finish().is_err());
    }

    #[test]
    fn show_adjusted_groups_runs() {
        let t =
            ShapedText { glyphs: vec![1, 2, 3], codes: vec![1, 2, 3], advances: vec![500.0; 3], kerning: vec![0.0; 3] };
        let mut c = ContentBuilder::new();
        c.begin_text().show_adjusted(&t, &[0.0, -120.0]).end_text();
        let bytes = c.finish().unwrap();
        assert_eq!(String::from_utf8(bytes).unwrap(), "BT\n[<00010002> -120 <0003>] TJ\nET\n");
    }
}
