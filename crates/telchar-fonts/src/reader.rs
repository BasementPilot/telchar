//! Big-endian binary reader for font tables.

use telchar_syntax::{Error, ErrorKind, Result};

pub(crate) fn font_error(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidStream, format!("font: {}", message.into()))
}

/// A bounds-checked cursor over font data.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    pub(crate) fn at(data: &'a [u8], pos: usize) -> Self {
        Self { data, pos }
    }

    pub(crate) fn skip(&mut self, n: usize) -> Result<()> {
        self.bytes(n).map(|_| ())
    }

    pub(crate) fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or_else(|| font_error("offset overflow"))?;
        let s = self.data.get(self.pos..end).ok_or_else(|| font_error("unexpected end of table"))?;
        self.pos = end;
        Ok(s)
    }

    pub(crate) fn u16(&mut self) -> Result<u16> {
        let b = self.bytes(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    pub(crate) fn i16(&mut self) -> Result<i16> {
        Ok(self.u16()? as i16)
    }

    pub(crate) fn u32(&mut self) -> Result<u32> {
        let b = self.bytes(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub(crate) fn i32(&mut self) -> Result<i32> {
        Ok(self.u32()? as i32)
    }
}

/// Reads a big-endian u16 at `pos`.
pub(crate) fn u16_at(data: &[u8], pos: usize) -> Result<u16> {
    Reader::at(data, pos).u16()
}
