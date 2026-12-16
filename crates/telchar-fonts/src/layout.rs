//! What the OpenType layout tables GPOS and GSUB have in common.

use crate::reader::{Reader, u16_at};
use telchar_syntax::Result;
use std::collections::BTreeMap;

/// The glyphs to which a subtable applies.
#[derive(Debug, Clone)]
pub(crate) enum Coverage {
    Glyphs(Vec<u16>),
    Ranges(Vec<(u16, u16, u16)>),
}

impl Coverage {
    pub(crate) fn parse(data: &[u8], at: usize) -> Result<Self> {
        let mut r = Reader::at(data, at);
        match r.u16()? {
            1 => {
                let n = r.u16()?;
                Ok(Self::Glyphs((0..n).map(|_| r.u16()).collect::<Result<_>>()?))
            }
            2 => {
                let n = r.u16()?;
                let ranges = (0..n).map(|_| Ok((r.u16()?, r.u16()?, r.u16()?))).collect::<Result<_>>()?;
                Ok(Self::Ranges(ranges))
            }
            _ => Ok(Self::Glyphs(Vec::new())),
        }
    }

    pub(crate) fn index(&self, glyph: u16) -> Option<usize> {
        match self {
            Self::Glyphs(g) => g.binary_search(&glyph).ok(),
            Self::Ranges(r) => r
                .iter()
                .find(|(s, e, _)| (*s..=*e).contains(&glyph))
                .map(|(s, _, start_index)| usize::from(*start_index) + usize::from(glyph - s)),
        }
    }

    pub(crate) fn glyphs(&self) -> Vec<(u16, usize)> {
        match self {
            Self::Glyphs(g) => g.iter().enumerate().map(|(i, &g)| (g, i)).collect(),
            Self::Ranges(r) => r
                .iter()
                .flat_map(|&(s, e, idx)| (s..=e).map(move |g| (g, usize::from(idx) + usize::from(g - s))))
                .collect(),
        }
    }
}

/// The classes of glyphs.
#[derive(Debug, Clone)]
pub(crate) enum ClassDef {
    Array { start: u16, classes: Vec<u16> },
    Ranges(Vec<(u16, u16, u16)>),
}

impl ClassDef {
    /// All glyphs belong to the class 0.
    pub(crate) fn none() -> Self {
        Self::Ranges(Vec::new())
    }

    pub(crate) fn parse(data: &[u8], at: usize) -> Result<Self> {
        let mut r = Reader::at(data, at);
        match r.u16()? {
            1 => {
                let start = r.u16()?;
                let n = r.u16()?;
                Ok(Self::Array { start, classes: (0..n).map(|_| r.u16()).collect::<Result<_>>()? })
            }
            2 => {
                let n = r.u16()?;
                Ok(Self::Ranges((0..n).map(|_| Ok((r.u16()?, r.u16()?, r.u16()?))).collect::<Result<_>>()?))
            }
            _ => Ok(Self::Ranges(Vec::new())),
        }
    }

    pub(crate) fn class(&self, glyph: u16) -> u16 {
        match self {
            Self::Array { start, classes } => {
                glyph.checked_sub(*start).and_then(|i| classes.get(usize::from(i))).copied().unwrap_or(0)
            }
            Self::Ranges(r) => r.iter().find(|(s, e, _)| (*s..=*e).contains(&glyph)).map_or(0, |(_, _, c)| *c),
        }
    }
}

/// The subtables of every lookup that a feature named `tag` refers to, in
/// lookup order, with their types. `extension` is the lookup type for
/// subtables that are elsewhere.
pub(crate) fn feature_subtables(table: &[u8], tag: &[u8; 4], extension: u16) -> Result<Vec<(u16, usize)>> {
    let feature_list = usize::from(u16_at(table, 6)?);
    let lookup_list = usize::from(u16_at(table, 8)?);
    let mut lookups: Vec<u16> = Vec::new();
    let count = u16_at(table, feature_list)?;
    for i in 0..usize::from(count) {
        let rec = feature_list + 2 + i * 6;
        if table.get(rec..rec + 4) != Some(tag) {
            continue;
        }
        let feature = feature_list + usize::from(u16_at(table, rec + 4)?);
        let n = u16_at(table, feature + 2)?;
        for j in 0..usize::from(n) {
            let l = u16_at(table, feature + 4 + j * 2)?;
            if !lookups.contains(&l) {
                lookups.push(l);
            }
        }
    }
    lookups.sort_unstable();
    let mut subtables = Vec::new();
    for l in lookups {
        let lookup = lookup_list + usize::from(u16_at(table, lookup_list + 2 + usize::from(l) * 2)?);
        let kind = u16_at(table, lookup)?;
        let sub_count = u16_at(table, lookup + 4)?;
        for s in 0..usize::from(sub_count) {
            let mut sub = lookup + usize::from(u16_at(table, lookup + 6 + s * 2)?);
            let mut sub_kind = kind;
            if kind == extension {
                sub_kind = u16_at(table, sub + 2)?;
                sub += Reader::at(table, sub + 4).u32()? as usize;
            }
            subtables.push((sub_kind, sub));
        }
    }
    Ok(subtables)
}

/// The single substitutions of a feature (GSUB lookup type 1), such as the
/// vertical forms of glyphs.
pub(crate) fn single_substitutions(gsub: &[u8], tag: &[u8; 4]) -> Result<BTreeMap<u16, u16>> {
    let mut map = BTreeMap::new();
    for (kind, sub) in feature_subtables(gsub, tag, 7)? {
        if kind != 1 {
            continue;
        }
        let format = u16_at(gsub, sub)?;
        for (glyph, index) in Coverage::parse(gsub, sub + usize::from(u16_at(gsub, sub + 2)?))?.glyphs() {
            let to = match format {
                1 => glyph.wrapping_add(u16_at(gsub, sub + 4)?),
                2 => u16_at(gsub, sub + 6 + index * 2)?,
                _ => continue,
            };
            map.entry(glyph).or_insert(to);
        }
    }
    Ok(map)
}
