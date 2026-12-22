//! What the OpenType layout tables GPOS and GSUB have in common.

use crate::reader::{Reader, font_error, u16_at};
use std::collections::{BTreeMap, BTreeSet};
use telchar_syntax::Result;

/// How much is still read of a feature. Damaged fonts can have thousands of
/// subtables that share their data, each of which would be read in full.
pub(crate) struct Budget(usize);

impl Budget {
    /// Fonts for Chinese have several hundred thousand entries.
    pub(crate) fn new() -> Self {
        Self(1 << 22)
    }

    pub(crate) fn take(&mut self, entries: usize) -> Result<()> {
        self.0 = self.0.checked_sub(entries).ok_or_else(|| font_error("a feature has too many entries"))?;
        Ok(())
    }
}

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
            2 => Ok(Self::Ranges(ranges(&mut r)?)),
            _ => Ok(Self::Glyphs(Vec::new())),
        }
    }

    pub(crate) fn index(&self, glyph: u16) -> Option<usize> {
        match self {
            Self::Glyphs(g) => g.binary_search(&glyph).ok(),
            Self::Ranges(r) => {
                range_of(r, glyph).map(|(s, _, start_index)| usize::from(start_index) + usize::from(glyph - s))
            }
        }
    }

    /// How many glyphs or ranges the table has.
    pub(crate) fn size(&self) -> usize {
        match self {
            Self::Glyphs(g) => g.len(),
            Self::Ranges(r) => r.len(),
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
    pub(crate) fn parse(data: &[u8], at: usize) -> Result<Self> {
        let mut r = Reader::at(data, at);
        match r.u16()? {
            1 => {
                let start = r.u16()?;
                let n = r.u16()?;
                Ok(Self::Array { start, classes: (0..n).map(|_| r.u16()).collect::<Result<_>>()? })
            }
            2 => Ok(Self::Ranges(ranges(&mut r)?)),
            _ => Ok(Self::Ranges(Vec::new())),
        }
    }

    /// How many glyphs or ranges the table has.
    pub(crate) fn size(&self) -> usize {
        match self {
            Self::Array { classes, .. } => classes.len(),
            Self::Ranges(r) => r.len(),
        }
    }

    pub(crate) fn class(&self, glyph: u16) -> u16 {
        match self {
            Self::Array { start, classes } => {
                glyph.checked_sub(*start).and_then(|i| classes.get(usize::from(i))).copied().unwrap_or(0)
            }
            Self::Ranges(r) => range_of(r, glyph).map_or(0, |(_, _, class)| class),
        }
    }
}

/// Reads ranges: the first glyph, the last one and a value. They should be in
/// order, but not all fonts follow that. A range ends before the next one.
fn ranges(r: &mut Reader<'_>) -> Result<Vec<(u16, u16, u16)>> {
    let n = r.u16()?;
    let mut ranges = (0..n).map(|_| Ok((r.u16()?, r.u16()?, r.u16()?))).collect::<Result<Vec<_>>>()?;
    ranges.retain(|(first, last, _)| first <= last);
    ranges.sort_by_key(|(first, _, _)| *first);
    let mut out: Vec<(u16, u16, u16)> = Vec::with_capacity(ranges.len());
    for range in ranges {
        if let Some(before) = out.last_mut().filter(|before| before.1 >= range.0) {
            if before.0 == range.0 {
                out.pop();
            } else {
                before.1 = range.0 - 1;
            }
        }
        out.push(range);
    }
    Ok(out)
}

/// The range that contains a glyph. This is asked for every pair of glyphs
/// that is shown, and fonts can have hundreds of ranges.
fn range_of(ranges: &[(u16, u16, u16)], glyph: u16) -> Option<(u16, u16, u16)> {
    let next = ranges.partition_point(|(first, _, _)| *first <= glyph);
    ranges.get(next.checked_sub(1)?).copied().filter(|(_, last, _)| glyph <= *last)
}

/// The last of `count` records of `size` bytes from `at` whose first number is
/// not greater than `glyph`.
fn record_for(data: &[u8], at: usize, count: u16, size: usize, glyph: u16) -> Result<Option<usize>> {
    let (mut low, mut high) = (0, usize::from(count));
    while low < high {
        let middle = (low + high) / 2;
        if u16_at(data, at + middle * size)? <= glyph { low = middle + 1 } else { high = middle }
    }
    Ok(low.checked_sub(1).map(|i| at + i * size))
}

/// The index of a glyph in a Coverage table, without reading all of it.
pub(crate) fn coverage_index(data: &[u8], at: usize, glyph: u16) -> Result<Option<usize>> {
    let (format, count) = (u16_at(data, at)?, u16_at(data, at + 2)?);
    let size = match format {
        1 => 2,
        2 => 6,
        _ => return Ok(None),
    };
    let Some(record) = record_for(data, at + 4, count, size, glyph)? else { return Ok(None) };
    let first = u16_at(data, record)?;
    if format == 1 {
        return Ok((first == glyph).then_some((record - at - 4) / 2));
    }
    if glyph > u16_at(data, record + 2)? {
        return Ok(None);
    }
    Ok(Some(usize::from(u16_at(data, record + 4)?) + usize::from(glyph - first)))
}

/// The class of a glyph in a ClassDef table, without reading all of it.
pub(crate) fn class_of(data: &[u8], at: usize, glyph: u16) -> Result<u16> {
    match u16_at(data, at)? {
        1 => match glyph.checked_sub(u16_at(data, at + 2)?) {
            Some(index) if index < u16_at(data, at + 4)? => u16_at(data, at + 6 + usize::from(index) * 2),
            _ => Ok(0),
        },
        2 => match record_for(data, at + 4, u16_at(data, at + 2)?, 6, glyph)? {
            Some(record) if glyph <= u16_at(data, record + 2)? => u16_at(data, record + 4),
            _ => Ok(0),
        },
        _ => Ok(0),
    }
}

/// The subtables of every lookup that a feature named `tag` refers to, in
/// lookup order, with their types. `extension` is the lookup type for
/// subtables that are elsewhere.
pub(crate) fn feature_subtables(
    table: &[u8],
    tag: &[u8; 4],
    extension: u16,
    budget: &mut Budget,
) -> Result<Vec<(u16, usize)>> {
    let feature_list = usize::from(u16_at(table, 6)?);
    let lookup_list = usize::from(u16_at(table, 8)?);
    let mut lookups: BTreeSet<u16> = BTreeSet::new();
    let count = u16_at(table, feature_list)?;
    for i in 0..usize::from(count) {
        let rec = feature_list + 2 + i * 6;
        if table.get(rec..rec + 4) != Some(tag) {
            continue;
        }
        let feature = feature_list + usize::from(u16_at(table, rec + 4)?);
        let n = u16_at(table, feature + 2)?;
        budget.take(usize::from(n))?;
        for j in 0..usize::from(n) {
            lookups.insert(u16_at(table, feature + 4 + j * 2)?);
        }
    }
    let mut subtables = Vec::new();
    // The same subtable again changes nothing.
    let mut known = BTreeSet::new();
    for l in lookups {
        let lookup = lookup_list + usize::from(u16_at(table, lookup_list + 2 + usize::from(l) * 2)?);
        let kind = u16_at(table, lookup)?;
        let sub_count = u16_at(table, lookup + 4)?;
        budget.take(usize::from(sub_count))?;
        for s in 0..usize::from(sub_count) {
            let mut sub = lookup + usize::from(u16_at(table, lookup + 6 + s * 2)?);
            let mut sub_kind = kind;
            if kind == extension {
                sub_kind = u16_at(table, sub + 2)?;
                sub += Reader::at(table, sub + 4).u32()? as usize;
            }
            if known.insert((sub_kind, sub)) {
                subtables.push((sub_kind, sub));
            }
        }
    }
    Ok(subtables)
}

/// The single substitutions of a feature (GSUB lookup type 1), such as the
/// vertical forms of glyphs.
pub(crate) fn single_substitutions(gsub: &[u8], tag: &[u8; 4]) -> Result<BTreeMap<u16, u16>> {
    let (mut map, mut budget) = (BTreeMap::new(), Budget::new());
    for (kind, sub) in feature_subtables(gsub, tag, 7, &mut budget)? {
        if kind != 1 {
            continue;
        }
        let format = u16_at(gsub, sub)?;
        let coverage = Coverage::parse(gsub, sub + usize::from(u16_at(gsub, sub + 2)?))?;
        let glyphs = coverage.glyphs();
        budget.take(coverage.size().max(glyphs.len()))?;
        for (glyph, index) in glyphs {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A table of format 2.
    fn table(ranges: &[[u16; 3]]) -> Vec<u8> {
        let head = [2, ranges.len() as u16];
        head.iter().chain(ranges.iter().flatten()).flat_map(|v| v.to_be_bytes()).collect()
    }

    #[test]
    fn ranges_are_found_like_one_by_one() {
        let ranges = [[3, 3, 7], [5, 9, 1], [10, 10, 2], [400, 500, 3], [65_000, 65_535, 4]];
        let mut mixed = ranges;
        mixed.reverse();
        mixed.swap(0, 2);
        for ranges in [&ranges[..], &mixed, &[], &[[8, 4, 9], [20, 30, 5]]] {
            let data = table(ranges);
            let (classes, coverage) = (ClassDef::parse(&data, 0).unwrap(), Coverage::parse(&data, 0).unwrap());
            for glyph in 0..=u16::MAX {
                let range = ranges.iter().find(|r| (r[0]..=r[1]).contains(&glyph));
                if ranges.is_sorted() && ranges.iter().all(|r| r[0] <= r[1]) {
                    assert_eq!(class_of(&data, 0, glyph).unwrap(), classes.class(glyph));
                    assert_eq!(coverage_index(&data, 0, glyph).unwrap(), coverage.index(glyph));
                }
                assert_eq!(classes.class(glyph), range.map_or(0, |r| r[2]), "{glyph}");
                assert_eq!(coverage.index(glyph), range.map(|r| usize::from(r[2]) + usize::from(glyph - r[0])));
            }
        }
        assert!(ClassDef::parse(&table(&ranges)[..20], 0).is_err(), "truncated");
    }

    #[test]
    fn single_glyphs_are_found() {
        let data = |numbers: &[u16]| numbers.iter().flat_map(|v| v.to_be_bytes()).collect::<Vec<u8>>();
        let (coverage, classes) = (data(&[1, 3, 4, 9, 70]), data(&[1, 3, 3, 4, 9, 70]));
        for glyph in 0..100 {
            assert_eq!(coverage_index(&coverage, 0, glyph).unwrap(), [4, 9, 70].iter().position(|g| *g == glyph));
            // The first glyph with a class is 3.
            let class = [4, 9, 70].get(usize::from(glyph).wrapping_sub(3)).copied().unwrap_or(0);
            assert_eq!(class_of(&classes, 0, glyph).unwrap(), class);
        }
        assert!(coverage_index(&coverage[..8], 0, 80).is_err(), "truncated");
        assert_eq!((coverage_index(&[0, 9, 0, 0], 0, 1).unwrap(), class_of(&[0, 9], 0, 1).unwrap()), (None, 0));
    }

    #[test]
    fn overlapping_ranges_name_each_glyph_once() {
        for ranges in [&[[0, 65_535, 0]; 300][..], &[[3, 9, 0], [5, 6, 20], [6, 6, 30]], &[[3, 9, 0], [3, 4, 20]]] {
            let coverage = Coverage::parse(&table(ranges), 0).unwrap();
            let expected: Vec<(u16, usize)> =
                (0..=u16::MAX).filter_map(|glyph| Some((glyph, coverage.index(glyph)?))).collect();
            assert_eq!(coverage.glyphs(), expected);
        }
    }
}
