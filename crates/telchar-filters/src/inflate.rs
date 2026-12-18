//! Inflate (RFC 1951) and the zlib wrapper (RFC 1950) used by FlateDecode (7.4.4).

use telchar_syntax::{Error, ErrorKind, Result};

pub(crate) const LENGTH_BASE: [u16; 29] =
    [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
pub(crate) const LENGTH_EXTRA: [u8; 29] =
    [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
pub(crate) const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145,
    8193, 12289, 16385, 24577,
];
pub(crate) const DIST_EXTRA: [u8; 30] =
    [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
/// Order of code length code lengths (RFC 1951 3.2.7).
pub(crate) const CLEN_ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

const MAX_BITS: usize = 15;

fn err(message: &str) -> Error {
    Error::new(ErrorKind::InvalidStream, format!("FlateDecode: {message}"))
}

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    bit_buf: u64,
    bit_count: u32,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0, bit_buf: 0, bit_count: 0 }
    }

    fn need(&mut self, n: u32) -> Result<()> {
        while self.bit_count < n {
            let b = *self.data.get(self.pos).ok_or_else(|| err("unexpected end of compressed data"))?;
            self.pos += 1;
            self.bit_buf |= u64::from(b) << self.bit_count;
            self.bit_count += 8;
        }
        Ok(())
    }

    /// Reads ahead as far as there are data, at least 15 bits if possible.
    fn refill(&mut self) {
        if let Some(next) = self.data.get(self.pos..).and_then(|rest| rest.first_chunk::<8>()) {
            // As many whole bytes as there is room for, without the last bit.
            let bytes = (63 - self.bit_count.min(63)) / 8;
            let mask = (1u64 << (8 * bytes)) - 1;
            self.bit_buf |= (u64::from_le_bytes(*next) & mask) << self.bit_count;
            self.pos += bytes as usize;
            self.bit_count += 8 * bytes;
            return;
        }
        while self.bit_count <= 55 {
            let Some(&b) = self.data.get(self.pos) else { return };
            self.pos += 1;
            self.bit_buf |= u64::from(b) << self.bit_count;
            self.bit_count += 8;
        }
    }

    fn bits(&mut self, n: u32) -> Result<u32> {
        if n == 0 {
            return Ok(0);
        }
        self.need(n)?;
        let v = (self.bit_buf & ((1u64 << n) - 1)) as u32;
        self.bit_buf >>= n;
        self.bit_count -= n;
        Ok(v)
    }

    fn align(&mut self) {
        let drop = self.bit_count % 8;
        self.bit_buf >>= drop;
        self.bit_count -= drop;
    }

    /// Byte position after the last consumed bit (whole bytes held in the buffer are returned).
    fn byte_position(&self) -> usize {
        self.pos - (self.bit_count / 8) as usize
    }
}

/// Codes up to this length are looked up instead of decoded bit by bit.
const FAST_BITS: usize = 10;

/// A canonical Huffman code: counts per length and symbols ordered by code.
struct Huffman {
    count: [u16; MAX_BITS + 1],
    symbol: Vec<u16>,
    /// For all values of the next bits: the symbol and, in the lowest four
    /// bits, the length of its code; 0 if the code is longer or not used.
    fast: Vec<u16>,
}

impl Huffman {
    /// Builds the code. Over-subscribed codes are errors; incomplete codes
    /// are allowed only when `allow_incomplete` (a single code of length 1).
    fn new(lengths: &[u8]) -> Result<Self> {
        let mut count = [0u16; MAX_BITS + 1];
        for &l in lengths {
            count[usize::from(l)] += 1;
        }
        let mut left: i32 = 1;
        for &c in &count[1..] {
            left = (left << 1) - i32::from(c);
            if left < 0 {
                return Err(err("over-subscribed Huffman code"));
            }
        }
        let used = lengths.len() - usize::from(count[0]);
        // RFC 1951 permits an incomplete code only for a single used symbol.
        if left > 0 && used > 1 {
            return Err(err("incomplete Huffman code"));
        }
        let mut offs = [0u16; MAX_BITS + 2];
        for len in 1..=MAX_BITS {
            offs[len + 1] = offs[len] + count[len];
        }
        let mut symbol = vec![0u16; lengths.len()];
        for (s, &l) in lengths.iter().enumerate() {
            if l != 0 {
                symbol[usize::from(offs[usize::from(l)])] = s as u16;
                offs[usize::from(l)] += 1;
            }
        }
        let mut fast = vec![0u16; 1 << FAST_BITS];
        let (mut code, mut index) = (0usize, 0usize);
        for (len, &codes) in count.iter().enumerate().take(FAST_BITS + 1).skip(1) {
            for _ in 0..codes {
                // Codes begin with their highest bit, all else with the lowest.
                let first = code.reverse_bits() >> (usize::BITS as usize - len);
                let entry = symbol[index] << 4 | len as u16;
                fast.iter_mut().skip(first).step_by(1 << len).for_each(|e| *e = entry);
                code += 1;
                index += 1;
            }
            code <<= 1;
        }
        Ok(Self { count, symbol, fast })
    }

    fn decode(&self, bits: &mut Bits<'_>) -> Result<u16> {
        if bits.bit_count < MAX_BITS as u32 {
            bits.refill();
        }
        let entry = self.fast[bits.bit_buf as usize & ((1 << FAST_BITS) - 1)];
        let length = u32::from(entry & 15);
        if length == 0 || length > bits.bit_count {
            return self.decode_bitwise(bits);
        }
        bits.bit_buf >>= length;
        bits.bit_count -= length;
        Ok(entry >> 4)
    }

    /// For long codes, the end of the data and errors.
    fn decode_bitwise(&self, bits: &mut Bits<'_>) -> Result<u16> {
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: i32 = 0;
        for len in 1..=MAX_BITS {
            code |= bits.bits(1)? as i32;
            let count = i32::from(self.count[len]);
            if code - count < first {
                return self
                    .symbol
                    .get((index + (code - first)) as usize)
                    .copied()
                    .ok_or_else(|| err("invalid Huffman code"));
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        Err(err("invalid Huffman code"))
    }
}

fn fixed_tables() -> Result<(Huffman, Huffman)> {
    let mut lengths = [0u8; 288];
    lengths[..144].fill(8);
    lengths[144..256].fill(9);
    lengths[256..280].fill(7);
    lengths[280..].fill(8);
    // The fixed distance code has 30 used codes of length 5 (codes 30 and 31
    // never occur); building it from 30 lengths would be incomplete, so use 32.
    let lit = Huffman::new(&lengths)?;
    let dist = Huffman::new(&[5u8; 32])?;
    Ok((lit, dist))
}

fn dynamic_tables(bits: &mut Bits<'_>) -> Result<(Huffman, Huffman)> {
    let hlit = bits.bits(5)? as usize + 257;
    let hdist = bits.bits(5)? as usize + 1;
    let hclen = bits.bits(4)? as usize + 4;
    if hlit > 286 || hdist > 30 {
        return Err(err("too many length or distance codes"));
    }
    let mut clen = [0u8; 19];
    for &i in &CLEN_ORDER[..hclen] {
        clen[i] = bits.bits(3)? as u8;
    }
    let clen_code = Huffman::new(&clen)?;
    let mut lengths = vec![0u8; hlit + hdist];
    let mut i = 0;
    while i < hlit + hdist {
        let sym = clen_code.decode(bits)?;
        let (value, repeat) = match sym {
            0..=15 => (sym as u8, 1),
            16 => {
                let prev = *lengths
                    .get(i.wrapping_sub(1))
                    .filter(|_| i > 0)
                    .ok_or_else(|| err("repeat with no previous length"))?;
                (prev, 3 + bits.bits(2)? as usize)
            }
            17 => (0, 3 + bits.bits(3)? as usize),
            _ => (0, 11 + bits.bits(7)? as usize),
        };
        if i + repeat > hlit + hdist {
            return Err(err("code lengths exceed the declared count"));
        }
        lengths[i..i + repeat].fill(value);
        i += repeat;
    }
    if lengths[256] == 0 {
        return Err(err("no end-of-block code"));
    }
    Ok((Huffman::new(&lengths[..hlit])?, Huffman::new(&lengths[hlit..])?))
}

/// Inflates raw deflate data. Returns the output and the number of input bytes consumed.
pub fn inflate(data: &[u8], max_output: usize) -> Result<(Vec<u8>, usize)> {
    let mut out = Vec::new();
    inflate_into(data, max_output, &mut out).map(|used| (out, used))
}

/// The number of bytes used. What comes before an error is in `out`.
fn inflate_into(data: &[u8], max_output: usize, out: &mut Vec<u8>) -> Result<usize> {
    let mut bits = Bits::new(data);
    out.reserve(data.len().saturating_mul(4).min(max_output));
    let mut fixed: Option<(Huffman, Huffman)> = None;
    loop {
        let last = bits.bits(1)? == 1;
        match bits.bits(2)? {
            0 => {
                bits.align();
                let len = bits.bits(16)?;
                let nlen = bits.bits(16)?;
                if len != !nlen & 0xFFFF {
                    return Err(err("stored block length check failed"));
                }
                // The bit buffer is byte aligned and may hold whole bytes.
                let start = bits.byte_position();
                let end = start + len as usize;
                let block = data.get(start..end).ok_or_else(|| err("truncated stored block"))?;
                out.extend_from_slice(block);
                bits = Bits { data, pos: end, bit_buf: 0, bit_count: 0 };
            }
            1 => {
                if fixed.is_none() {
                    fixed = Some(fixed_tables()?);
                }
                if let Some((lit, dist)) = &fixed {
                    codes(&mut bits, out, lit, dist, max_output)?;
                }
            }
            2 => {
                let (lit, dist) = dynamic_tables(&mut bits)?;
                codes(&mut bits, out, &lit, &dist, max_output)?;
            }
            _ => return Err(err("invalid block type 3")),
        }
        if out.len() > max_output {
            return Err(Error::new(ErrorKind::LimitExceeded, "FlateDecode: decoded data exceeds the limit"));
        }
        if last {
            return Ok(bits.byte_position());
        }
    }
}

fn codes(bits: &mut Bits<'_>, out: &mut Vec<u8>, lit: &Huffman, dist: &Huffman, max_output: usize) -> Result<()> {
    loop {
        let sym = lit.decode(bits)?;
        match sym {
            0..=255 => out.push(sym as u8),
            256 => return Ok(()),
            _ => {
                let i = usize::from(sym - 257);
                let (&base, &extra) =
                    LENGTH_BASE.get(i).zip(LENGTH_EXTRA.get(i)).ok_or_else(|| err("invalid length symbol"))?;
                let length = usize::from(base) + bits.bits(u32::from(extra))? as usize;
                let d = usize::from(dist.decode(bits)?);
                let (&dbase, &dextra) =
                    DIST_BASE.get(d).zip(DIST_EXTRA.get(d)).ok_or_else(|| err("invalid distance symbol"))?;
                let distance = usize::from(dbase) + bits.bits(u32::from(dextra))? as usize;
                if distance > out.len() {
                    return Err(err("distance too far back"));
                }
                if out.len() + length > max_output {
                    return Err(Error::new(ErrorKind::LimitExceeded, "FlateDecode: decoded data exceeds the limit"));
                }
                let start = out.len() - distance;
                if distance >= length {
                    out.extend_from_within(start..start + length);
                } else {
                    for k in 0..length {
                        let b = out[start + k];
                        out.push(b);
                    }
                }
            }
        }
    }
}

/// Adler-32 checksum (RFC 1950 8.2).
#[must_use]
pub fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65_521;
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5552) {
        for &x in chunk {
            a += u32::from(x);
            b += a;
        }
        a %= MOD;
        b %= MOD;
    }
    (b << 16) | a
}

/// Decodes a zlib stream (RFC 1950): header, deflate data, Adler-32.
///
/// A wrong checksum is an error. A missing one is not, because the deflate
/// data say themselves where they end: there are PDF files whose streams stop
/// there.
pub fn decode_zlib(data: &[u8], max_output: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    zlib_into(data, max_output, &mut out).map(|()| out)
}

/// What comes before an error is in `out`.
pub(crate) fn zlib_into(data: &[u8], max_output: usize, out: &mut Vec<u8>) -> Result<()> {
    let [cmf, flg, ..] = *data else { return Err(err("truncated zlib header")) };
    if cmf & 0x0F != 8 || cmf >> 4 > 7 {
        return Err(err("zlib header: compression method shall be deflate with a window of at most 32 KiB"));
    }
    if (u16::from(cmf) * 256 + u16::from(flg)) % 31 != 0 {
        return Err(err("zlib header check bits are wrong"));
    }
    if flg & 0x20 != 0 {
        return Err(err("zlib preset dictionaries are not permitted"));
    }
    let used = inflate_into(&data[2..], max_output, out)?;
    if let Some(&[a, b, c, d]) = data.get(2 + used..2 + used + 4)
        && adler32(out) != u32::from_be_bytes([a, b, c, d])
    {
        return Err(err("Adler-32 checksum mismatch"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: usize = 1 << 30;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    /// Vectors produced by the zlib reference implementation.
    #[test]
    fn zlib_reference_vectors() {
        assert_eq!(decode_zlib(&hex("789ccb48cdc9c90700062c0215"), LIMIT).unwrap(), b"hello");
        assert_eq!(decode_zlib(&hex("789c030000000001"), LIMIT).unwrap(), b"");
        // Stored block (level 0).
        assert_eq!(decode_zlib(&hex("7801010500faff68656c6c6f062c0215"), LIMIT).unwrap(), b"hello");
    }

    #[test]
    fn adler32_rfc_example() {
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
        assert_eq!(adler32(b""), 1);
    }

    #[test]
    fn header_errors() {
        assert!(decode_zlib(&hex("789d"), LIMIT).is_err(), "check bits");
        assert!(decode_zlib(&hex("79"), LIMIT).is_err(), "truncated");
        assert!(decode_zlib(&hex("88980000"), LIMIT).is_err(), "window too large");
        assert!(decode_zlib(&hex("78bb"), LIMIT).is_err(), "preset dictionary");
        assert!(decode_zlib(&hex("789ccb48cdc9c90700062c0216"), LIMIT).is_err(), "checksum");
        assert!(decode_zlib(&hex("789ccb48cdc9c907"), LIMIT).is_err(), "truncated data");
        for without in ["789ccb48cdc9c90700", "789ccb48cdc9c90700062c"] {
            assert_eq!(decode_zlib(&hex(without), LIMIT).unwrap(), b"hello", "missing checksum");
        }
    }

    #[test]
    fn invalid_block_type() {
        // BFINAL=1, BTYPE=11.
        assert!(inflate(&[0x07], LIMIT).is_err());
    }

    /// Numbers that look random.
    fn numbers(mut state: u32) -> impl FnMut() -> u32 {
        move || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            state >> 12
        }
    }

    #[test]
    fn looked_up_codes_are_the_same_as_decoded_ones() {
        // Codes with all lengths from 1 to 15, only short ones, some around
        // the limit of the table, and a single one.
        let all: Vec<u8> = (1..=15).chain([15]).collect();
        let mixed: Vec<u8> = [vec![9; 256], vec![10; 256], vec![11; 512]].concat();
        for lengths in [all, vec![2; 4], mixed, vec![0, 1]] {
            let code = Huffman::new(&lengths).unwrap();
            let mut next = numbers(7);
            let data: Vec<u8> = (0..4000).map(|_| next() as u8).collect();
            for end in (0..40).chain([4000]) {
                let (mut quick, mut slow) = (Bits::new(&data[..end]), Bits::new(&data[..end]));
                loop {
                    let (a, b) = (code.decode(&mut quick), code.decode_bitwise(&mut slow));
                    assert_eq!(a.as_ref().ok(), b.as_ref().ok());
                    let (Ok(_), Ok(_)) = (a, b) else { break };
                    assert_eq!(quick.byte_position(), slow.byte_position());
                }
            }
        }
    }

    #[test]
    fn the_end_is_found_after_reading_ahead() {
        use crate::deflate::{Level, deflate};
        let mut next = numbers(3);
        let words: Vec<u8> = (0..3000).map(|i| if i % 7 < 5 { b'a' + (next() % 9) as u8 } else { b' ' }).collect();
        let noise: Vec<u8> = (0..500).map(|_| next() as u8).collect();
        for plain in [&words[..], &noise, b"hello", b""] {
            let data = deflate(plain, Level::Default);
            assert_eq!(inflate(&data, LIMIT).unwrap(), (plain.to_vec(), data.len()));
            // What follows does not belong to it.
            let longer = [&data[..], &[0xFF; 20]].concat();
            assert_eq!(inflate(&longer, LIMIT).unwrap(), (plain.to_vec(), data.len()));
            for end in 0..data.len() {
                assert!(inflate(&data[..end], LIMIT).is_err(), "{end} of {}", data.len());
            }
        }
        // A block with fixed codes, then one with stored bytes.
        let two = [&hex("ca48cdc9c907040300fcff")[..], b"abc"].concat();
        assert_eq!(inflate(&two, LIMIT).unwrap(), (b"helloabc".to_vec(), two.len()));
    }
}
