//! Bitmaps and the memory they may use.

use super::bad;
use telchar_syntax::{Error, ErrorKind, Result};

/// The memory that decoding may still use, and how much it may still draw.
pub(super) struct Budget {
    left: usize,
    pixels: usize,
}

impl Budget {
    /// `bytes` is the limit for the decoded, packed image. Symbols, auxiliary
    /// buffers and the page with one byte per pixel need more.
    pub(super) fn new(bytes: usize) -> Self {
        Self { left: bytes.saturating_mul(8), pixels: bytes.saturating_mul(32) }
    }

    pub(super) fn take(&mut self, bytes: usize) -> Result<()> {
        self.left = self
            .left
            .checked_sub(bytes)
            .ok_or_else(|| Error::new(ErrorKind::LimitExceeded, "JBIG2 data needs more memory than the limit"))?;
        Ok(())
    }

    /// Counts a symbol or pattern that is drawn. A few bytes can draw large
    /// ones very often at the same place. Short rows need more time per pixel.
    pub(super) fn draws(&mut self, part: &Bitmap) -> Result<()> {
        self.pixels = self
            .pixels
            .checked_sub(part.width.saturating_add(16).saturating_mul(part.height))
            .ok_or_else(|| Error::new(ErrorKind::LimitExceeded, "JBIG2 data draws too many symbols or patterns"))?;
        Ok(())
    }

    pub(super) fn bitmap(&mut self, width: usize, height: usize) -> Result<Bitmap> {
        let size = width.saturating_mul(height);
        self.take(size.saturating_add(64))?;
        Ok(Bitmap { width, height, data: vec![0; size] })
    }
}

/// How pixels are combined (T.88, 7.4.1.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Operator {
    Or,
    And,
    Xor,
    Xnor,
    Replace,
}

impl Operator {
    pub(super) fn from_bits(bits: u32) -> Result<Self> {
        Ok(match bits {
            0 => Self::Or,
            1 => Self::And,
            2 => Self::Xor,
            3 => Self::Xnor,
            4 => Self::Replace,
            _ => return Err(bad("an unknown combination operator (T.88, 7.4.1.5)")),
        })
    }
}

/// Pixels with one byte each, 0 or 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Bitmap {
    pub(super) width: usize,
    pub(super) height: usize,
    pub(super) data: Vec<u8>,
}

impl Bitmap {
    /// Pixels outside of the bitmap are 0.
    pub(super) fn get(&self, x: i64, y: i64) -> u8 {
        match (usize::try_from(x), usize::try_from(y)) {
            (Ok(x), Ok(y)) if x < self.width && y < self.height => self.data[y * self.width + x],
            _ => 0,
        }
    }

    pub(super) fn row(&self, y: usize) -> &[u8] {
        &self.data[y * self.width..(y + 1) * self.width]
    }

    /// Draws `other` with its first pixel at (x, y); what is outside is
    /// ignored.
    pub(super) fn draw(&mut self, other: &Self, x: i64, y: i64, operator: Operator) {
        let clip = |at: i64, length: usize, most: usize| {
            let from = at.saturating_neg().clamp(0, length as i64);
            let to = (most as i64).saturating_sub(at).clamp(from, length as i64);
            from as usize..to as usize
        };
        let columns = clip(x, other.width, self.width);
        if columns.is_empty() {
            return;
        }
        let left = (x + columns.start as i64) as usize;
        for row in clip(y, other.height, self.height) {
            let start = (y + row as i64) as usize * self.width + left;
            let from = &other.row(row)[columns.clone()];
            let to = &mut self.data[start..start + from.len()];
            match operator {
                Operator::Or => to.iter_mut().zip(from).for_each(|(a, b)| *a |= b),
                Operator::And => to.iter_mut().zip(from).for_each(|(a, b)| *a &= b),
                Operator::Xor => to.iter_mut().zip(from).for_each(|(a, b)| *a ^= b),
                Operator::Xnor => to.iter_mut().zip(from).for_each(|(a, b)| *a ^= b ^ 1),
                Operator::Replace => to.copy_from_slice(from),
            }
        }
    }

    /// A part whose place can be partly outside.
    pub(super) fn part(&self, x: i64, y: i64, width: usize, height: usize, budget: &mut Budget) -> Result<Self> {
        let mut part = budget.bitmap(width, height)?;
        part.draw(self, x.saturating_neg(), y.saturating_neg(), Operator::Replace);
        Ok(part)
    }
}
