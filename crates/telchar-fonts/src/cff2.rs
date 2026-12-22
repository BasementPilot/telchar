//! CFF2 outlines (ISO/IEC 14496-22, 5.4.3), which PDF does not know: they
//! are converted to the Compact Font Format for chosen coordinates.

use crate::cff::{
    FontPart, MAX_FONTS, MAX_SUBROUTINES, Program, Strings, dict_with, find, font_matrix, font_select, index_with,
    offset, registry, write_entry,
};
use crate::charstring::{Subroutines, Variation, add_to, resolve};
use crate::reader::{Reader, font_error};
use crate::variation::Store;
use telchar_syntax::Result;

const CHAR_STRINGS: u16 = 17;
const PRIVATE: u16 = 18;
const SUBRS: u16 = 19;
const VSINDEX: u16 = 22;
const VARIATION_STORE: u16 = 24;
const FONT_MATRIX: u16 = 1207;
const FD_ARRAY: u16 = 1236;
const FD_SELECT: u16 = 1237;

/// The `CFF ` table for an instance. It is CID-keyed, and the CIDs are the
/// glyph indices. `advances` are those of the instance.
pub(crate) fn convert(
    data: &[u8],
    coordinates: &[f64],
    name: &str,
    units_per_em: u16,
    advances: &[u16],
) -> Result<Vec<u8>> {
    let mut r = Reader::new(data);
    if r.bytes(1)?[0] != 2 {
        return Err(font_error("unknown version of a CFF2 table"));
    }
    r.skip(1)?;
    let header = usize::from(r.bytes(1)?[0]);
    let length = usize::from(r.u16()?);
    let top = data.get(header..header + length).ok_or_else(|| font_error("CFF2 is truncated"))?;
    let top = dict_with(top, Some(&[]))?;
    let (global, _) = index_with(data, header + length, 4)?;
    // Without a variation store nothing can vary.
    let scalars = match offset(&top, VARIATION_STORE) {
        Some(at) => Store::parse(data, at + 2, coordinates)?.factors(),
        None => Vec::new(),
    };
    let at = offset(&top, CHAR_STRINGS).ok_or_else(|| font_error("CFF2 has no CharStrings"))?;
    let (glyphs, _) = index_with(data, at, 4)?;
    let count = u16::try_from(glyphs.len()).ok().filter(|&n| n > 0 && n != u16::MAX);
    let count = count.ok_or_else(|| font_error("CFF2 has no glyphs"))?;
    let at = offset(&top, FD_ARRAY).ok_or_else(|| font_error("CFF2 has no FDArray"))?;

    let mut strings = Strings::default();
    let mut fonts = Vec::new();
    // The local subroutines and the first set of regions of each Font DICT.
    let mut locals = Vec::new();
    let dicts = index_with(data, at, 4)?.0;
    if dicts.len() > MAX_FONTS {
        return Err(font_error("CFF2 has more Font DICTs than CFF permits"));
    }
    let mut entries = 0;
    for range in dicts {
        let font = dict_with(&data[range], Some(&[]))?;
        let mut private_dict = Vec::new();
        let (mut subrs, mut set) = (Vec::new(), 0);
        if let Some([size, start]) = find(&font, PRIVATE).map(|e| e.operands.as_slice()) {
            let (size, start) = (size.max(0.0) as usize, start.max(0.0) as usize);
            let private = data.get(start..start.saturating_add(size));
            let private = private.ok_or_else(|| font_error("Private DICT out of range"))?;
            let private = dict_with(private, Some(&scalars))?;
            for entry in private.iter().filter(|e| !matches!(e.operator, SUBRS | VSINDEX)) {
                write_entry(&mut private_dict, entry.operator, &entry.operands);
            }
            set = offset(&private, VSINDEX).unwrap_or(0);
            if let Some(at) = offset(&private, SUBRS).filter(|&at| at != 0) {
                subrs = index_with(data, start.saturating_add(at), 4)?.0;
                entries += subrs.len();
                if entries > MAX_SUBROUTINES {
                    return Err(font_error("the Font DICTs have too many subroutines"));
                }
            }
        }
        let sid = strings.add(format!("{name}-{}", fonts.len()).as_bytes())?;
        let mut dict = Vec::new();
        write_entry(&mut dict, 1238, &[f64::from(sid)]);
        fonts.push(FontPart { dict, private: private_dict, subrs: Vec::new() });
        locals.push((subrs, set));
    }
    let select = match offset(&top, FD_SELECT) {
        Some(at) => font_select(data, at, count)?,
        None => vec![(0, 0)],
    };

    let (mut char_strings, mut total) = (Vec::with_capacity(glyphs.len()), 0);
    let mut chosen = Vec::with_capacity(glyphs.len());
    for (glyph, range) in (0u16..).zip(glyphs) {
        let after = select.partition_point(|&(first, _)| first <= glyph);
        let font = after.checked_sub(1).map_or(0, |i| select[i].1);
        let local = locals.get(usize::from(font)).ok_or_else(|| font_error("FDSelect names a missing Font DICT"))?;
        let subrs = Subroutines { data, global: &global, local: &local.0 };
        let variation = Variation { scalars: &scalars, index: local.1 };
        let width = f64::from(advances.get(usize::from(glyph)).copied().unwrap_or(0));
        add_to(&mut char_strings, &mut total, resolve(&data[range], &subrs, Some((variation, width)))?.1)?;
        chosen.push(font);
    }

    let mut out = Vec::new();
    registry(&mut out, &mut strings)?;
    match find(&top, FONT_MATRIX) {
        Some(matrix) => write_entry(&mut out, FONT_MATRIX, &matrix.operands),
        None => font_matrix(&mut out, units_per_em),
    }
    Program {
        name,
        top: out,
        strings,
        global: Vec::new(),
        char_strings,
        charset: (0..count).collect(),
        fonts,
        select: Some(chosen),
    }
    .write()
}
