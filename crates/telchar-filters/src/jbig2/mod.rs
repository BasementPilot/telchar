//! JBIG2Decode (ISO 32000-2 7.4.7): black-and-white images coded according
//! to ITU-T T.88 | ISO/IEC 14492, without its colour extension, which PDF
//! does not permit.
//!
//! Clauses and annexes in comments of this module are those of T.88.

mod bitmap;
mod file;
mod generic;
mod halftone;
mod huffman;
mod segment;
mod symbol;

pub use file::Jbig2Image;

use bitmap::{Bitmap, Budget, Operator};
use generic::{GenericParams, Place, RefinementParams, decode_generic, decode_generic_mmr, decode_refinement};
use halftone::{HalftoneParams, decode_halftone, decode_patterns};
use huffman::Huffman;
use segment::{Decoder, Page};
use telchar_syntax::{Error, ErrorKind, Result};

fn bad(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidStream, message)
}

/// How many bits the numbers below `count` need.
fn log2_ceil(count: usize) -> u32 {
    usize::BITS - count.saturating_sub(1).leading_zeros()
}

/// Reads big-endian numbers.
struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    fn rest(&self) -> &'a [u8] {
        self.data.get(self.at..).unwrap_or(&[])
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8]> {
        let part = self.rest().get(..count).ok_or_else(|| bad("JBIG2 data end too early"))?;
        self.at += count;
        Ok(part)
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16> {
        Ok(self.take(2)?.iter().fold(0, |v, b| v << 8 | u16::from(*b)))
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(self.take(4)?.iter().fold(0, |v, b| v << 8 | u32::from(*b)))
    }

    fn i32(&mut self) -> Result<i32> {
        Ok(self.u32()? as i32)
    }

    fn places(&mut self, count: usize) -> Result<Vec<Place>> {
        (0..count).map(|_| Ok((self.u8()? as i8, self.u8()? as i8))).collect()
    }
}

/// Decodes a page as the filter does: rows of whole bytes, in which black is
/// 0. `globals` are the decoded data of the stream `JBIG2Globals`.
///
/// `max_output` limits the size of the image in bytes, and thereby the
/// memory for symbols and intermediate results.
pub fn decode_jbig2(data: &[u8], globals: Option<&[u8]>, max_output: usize) -> Result<Vec<u8>> {
    let mut decoder = Decoder::new(max_output);
    for part in [globals.unwrap_or(&[]), data] {
        decoder.read(part)?;
    }
    let Page { bitmap, .. } = decoder.finish()?;
    if bitmap.width == 0 {
        return Ok(Vec::new());
    }
    let mut out = Vec::with_capacity(bitmap.width.div_ceil(8) * bitmap.height);
    for y in 0..bitmap.height {
        // The filter inverts the image, as it has black as 1.
        let pack = |pixels: &[u8]| pixels.iter().enumerate().fold(0xFF, |byte, (i, pixel)| byte & !(pixel << (7 - i)));
        out.extend(bitmap.row(y).chunks(8).map(pack));
    }
    Ok(out)
}
