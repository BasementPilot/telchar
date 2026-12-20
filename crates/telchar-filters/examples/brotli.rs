//! Decodes Brotli data for `tools/make_brotli_data.py --check`.
//!
//! `brotli <file>`: the file has streams, each after its length in four bytes
//! (the lowest first). The output has the same form; a length of 0xFFFFFFFF stands
//! for a stream with an error.

use std::io::Write;
use telchar_filters::decode_brotli;

fn main() -> std::io::Result<()> {
    let Some(path) = std::env::args().nth(1) else { return Err(std::io::Error::other("usage: brotli <file>")) };
    let data = std::fs::read(path)?;
    let mut rest = data.as_slice();
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    while let Some((length, after)) = rest.split_first_chunk::<4>() {
        let (stream, after) = after.split_at(u32::from_le_bytes(*length) as usize);
        rest = after;
        match decode_brotli(stream, 64 << 20) {
            Ok(decoded) => {
                out.write_all(&(decoded.len() as u32).to_le_bytes())?;
                out.write_all(&decoded)?;
            }
            Err(_) => out.write_all(&[0xFF; 4])?,
        }
    }
    Ok(())
}
