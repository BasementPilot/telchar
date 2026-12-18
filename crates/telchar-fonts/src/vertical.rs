//! Metrics and glyphs for vertical writing: the tables `vhea`, `vmtx` and
//! `VORG`, and the feature `vert` of GSUB (ISO/IEC 14496-22).

use crate::layout::single_substitutions;
use crate::reader::{Reader, u16_at};
use std::collections::BTreeMap;
use telchar_syntax::Result;

/// Vertical data of a font. Everything is optional.
#[derive(Debug, Clone, Default)]
pub(crate) struct Vertical {
    /// Advances; the last one applies to the glyphs that follow.
    advances: Vec<u16>,
    /// Top side bearings.
    bearings: Vec<i16>,
    /// Vertical origins: the default and those that differ.
    origins: Option<(i16, BTreeMap<u16, i16>)>,
    forms: BTreeMap<u16, u16>,
}

impl Vertical {
    /// Damaged tables are ignored like missing ones.
    pub(crate) fn load<'a>(table: impl Fn(&[u8; 4]) -> Option<&'a [u8]>, num_glyphs: u16) -> Self {
        let (advances, bearings) = table(b"vhea")
            .zip(table(b"vmtx"))
            .and_then(|(vhea, vmtx)| metrics(vhea, vmtx, num_glyphs).ok())
            .unwrap_or_default();
        let mut forms = table(b"GSUB").and_then(|t| single_substitutions(t, b"vert").ok()).unwrap_or_default();
        forms.retain(|_, to| *to < num_glyphs);
        Self { advances, bearings, origins: table(b"VORG").and_then(|t| origins(t).ok()), forms }
    }

    pub(crate) fn has_metrics(&self) -> bool {
        !self.advances.is_empty()
    }

    pub(crate) fn advance(&self, glyph: u16) -> Option<u16> {
        self.advances.get(usize::from(glyph)).or(self.advances.last()).copied()
    }

    pub(crate) fn bearing(&self, glyph: u16) -> Option<i16> {
        self.bearings.get(usize::from(glyph)).copied()
    }

    pub(crate) fn origin(&self, glyph: u16) -> Option<i16> {
        self.origins.as_ref().map(|(default, others)| others.get(&glyph).copied().unwrap_or(*default))
    }

    pub(crate) fn form(&self, glyph: u16) -> u16 {
        self.forms.get(&glyph).copied().unwrap_or(glyph)
    }
}

fn metrics(vhea: &[u8], vmtx: &[u8], num_glyphs: u16) -> Result<(Vec<u16>, Vec<i16>)> {
    let long = u16_at(vhea, 34)?.min(num_glyphs);
    let mut r = Reader::new(vmtx);
    let (mut advances, mut bearings) = (Vec::new(), Vec::new());
    for _ in 0..long {
        advances.push(r.u16()?);
        bearings.push(r.i16()?);
    }
    for _ in long..num_glyphs {
        bearings.push(r.i16()?);
    }
    Ok((advances, bearings))
}

fn origins(vorg: &[u8]) -> Result<(i16, BTreeMap<u16, i16>)> {
    let mut r = Reader::at(vorg, 4);
    let default = r.i16()?;
    let count = r.u16()?;
    Ok((default, (0..count).map(|_| Ok((r.u16()?, r.i16()?))).collect::<Result<_>>()?))
}
