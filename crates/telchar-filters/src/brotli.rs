//! Decoding of Brotli data (RFC 7932), which WOFF2 font files contain. PDF 2.0
//! has no filter for it.

use telchar_syntax::{Error, ErrorKind, Result};

/// The words of appendix A, read from the Brotli library by
/// `tools/make_brotli_data.py`.
static DICTIONARY: &[u8; 122_784] = include_bytes!("brotli_dictionary.bin");

/// How many bits the number of a word has, by its length (8).
const WORD_BITS: [u32; 25] = [0, 0, 0, 0, 10, 10, 11, 11, 10, 10, 10, 10, 10, 9, 9, 8, 7, 7, 8, 7, 7, 6, 6, 5, 5];

fn err(message: &str) -> Error {
    Error::new(ErrorKind::InvalidStream, format!("Brotli: {message}"))
}

/// Decodes Brotli data of at most `max_output` bytes.
pub fn decode_brotli(data: &[u8], max_output: usize) -> Result<Vec<u8>> {
    let mut decoder = Decoder { bits: Bits { data, at: 0 }, out: Vec::new(), recent: [4, 11, 15, 16], max_output };
    let window = decoder.window()?;
    while !decoder.meta_block(window)? {}
    Ok(decoder.out)
}

/// Reads numbers, the lowest bit first.
struct Bits<'a> {
    data: &'a [u8],
    /// The number of the next bit.
    at: usize,
}

impl Bits<'_> {
    /// At least 25 further bits, with zeros after the end of the data.
    fn peek(&self) -> u32 {
        let at = self.at / 8;
        let word = match self.data.get(at..at + 4) {
            Some(&[a, b, c, d]) => u32::from_le_bytes([a, b, c, d]),
            _ => {
                let mut word = [0; 4];
                for (to, from) in word.iter_mut().zip(self.data.get(at..).unwrap_or_default()) {
                    *to = *from;
                }
                u32::from_le_bytes(word)
            }
        };
        word >> (self.at % 8)
    }

    fn take(&mut self, count: u32) -> Result<()> {
        self.at += count as usize;
        if self.at > self.data.len() * 8 {
            return Err(err("the data end too early"));
        }
        Ok(())
    }

    /// A number of at most 24 bits.
    fn read(&mut self, count: u32) -> Result<usize> {
        let value = self.peek() & ((1 << count) - 1);
        self.take(count)?;
        Ok(value as usize)
    }

    /// Goes to the next byte. The bits before it shall be 0.
    fn align(&mut self) -> Result<()> {
        if self.read((8 - self.at % 8) as u32 % 8)? != 0 {
            return Err(err("bits that are left over shall be 0"));
        }
        Ok(())
    }

    fn bytes(&mut self, count: usize) -> Result<&[u8]> {
        let at = self.at / 8;
        let found = at.checked_add(count).and_then(|end| self.data.get(at..end));
        let found = found.ok_or_else(|| err("the data end too early"))?;
        self.at += count * 8;
        Ok(found)
    }
}

/// The longest codes that the table for quick access has.
const QUICK: u32 = 8;

/// A prefix code (3.2).
struct Code {
    /// The symbols and lengths of codes with at most 8 bits; a length of 0 is for
    /// longer ones.
    quick: Vec<(u16, u8)>,
    /// How many codes each length has.
    counts: [u16; 16],
    /// The symbols in the order of their codes.
    symbols: Vec<u16>,
}

impl Code {
    /// A code from the lengths of all symbols, which shall be complete.
    fn new(lengths: &[u8]) -> Self {
        let mut counts = [0u16; 16];
        for &length in lengths {
            counts[usize::from(length)] += 1;
        }
        counts[0] = 0;
        let mut next = [0usize; 16];
        for length in 1..16 {
            next[length] = next[length - 1] + usize::from(counts[length - 1]);
        }
        let mut symbols = vec![0; counts.iter().map(|count| usize::from(*count)).sum()];
        for (symbol, &length) in (0u16..).zip(lengths) {
            if length != 0 {
                symbols[next[usize::from(length)]] = symbol;
                next[usize::from(length)] += 1;
            }
        }
        let mut quick = vec![(0, 0); 1 << QUICK];
        let (mut code, mut at) = (0u32, 0);
        for length in 1..=QUICK {
            for _ in 0..counts[length as usize] {
                // Codes begin with their highest bit.
                let first = (code.reverse_bits() >> (32 - length)) as usize;
                for place in (first..1 << QUICK).step_by(1 << length) {
                    quick[place] = (symbols[at], length as u8);
                }
                (code, at) = (code + 1, at + 1);
            }
            code <<= 1;
        }
        Self { quick, counts, symbols }
    }

    /// A code without bits for the only symbol.
    fn single(symbol: u16) -> Self {
        Self { quick: Vec::new(), counts: [0; 16], symbols: vec![symbol] }
    }

    fn read(&self, bits: &mut Bits<'_>) -> Result<usize> {
        if self.quick.is_empty() {
            return Ok(self.symbols.first().map_or(0, |symbol| usize::from(*symbol)));
        }
        let word = bits.peek();
        let (symbol, length) = self.quick[(word & ((1 << QUICK) - 1)) as usize];
        if length != 0 {
            bits.take(u32::from(length))?;
            return Ok(usize::from(symbol));
        }
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for length in 1..16 {
            code |= (word >> (length - 1) & 1) as i32;
            let count = i32::from(self.counts[length as usize]);
            if code - first < count {
                bits.take(length)?;
                let symbol = self.symbols.get((index + code - first) as usize);
                return symbol.map(|symbol| usize::from(*symbol)).ok_or_else(|| err("unknown code"));
            }
            (index, first, code) = (index + count, (first + count) << 1, code << 1);
        }
        Err(err("unknown code"))
    }
}

/// The blocks of one kind: literals, commands or distances (6).
struct Blocks {
    /// How many types there are.
    types: usize,
    /// The codes for the next type and length, if there are several types.
    codes: Option<(Code, Code)>,
    current: usize,
    previous: usize,
    /// What is left of the current block.
    left: usize,
}

impl Blocks {
    fn read(bits: &mut Bits<'_>) -> Result<Self> {
        let types = read_count(bits)?;
        let (mut codes, mut left) = (None, usize::MAX);
        if types > 1 {
            let kinds = read_code(bits, types + 2)?;
            let lengths = read_code(bits, 26)?;
            left = block_length(&lengths, bits)?;
            codes = Some((kinds, lengths));
        }
        Ok(Self { types, codes, current: 0, previous: 1, left })
    }

    /// The type of the block for the next element.
    fn next(&mut self, bits: &mut Bits<'_>) -> Result<usize> {
        if self.left == 0
            && let Some((kinds, lengths)) = &self.codes
        {
            let next = match kinds.read(bits)? {
                0 => self.previous,
                1 => (self.current + 1) % self.types,
                code => code - 2,
            };
            (self.previous, self.current) = (self.current, next);
            self.left = block_length(lengths, bits)?;
        }
        self.left -= 1;
        Ok(self.current)
    }
}

fn block_length(code: &Code, bits: &mut Bits<'_>) -> Result<usize> {
    const BASE: [u16; 26] = [
        1, 5, 9, 13, 17, 25, 33, 41, 49, 65, 81, 97, 113, 145, 177, 209, 241, 305, 369, 497, 753, 1265, 2289, 4337,
        8433, 16625,
    ];
    const EXTRA: [u8; 26] = [2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 6, 6, 7, 8, 9, 10, 11, 12, 13, 24];
    let symbol = code.read(bits)?;
    Ok(usize::from(BASE[symbol]) + bits.read(u32::from(EXTRA[symbol]))?)
}

/// A number from 1 to 256 (9.2).
fn read_count(bits: &mut Bits<'_>) -> Result<usize> {
    if bits.read(1)? == 0 {
        return Ok(1);
    }
    let count = bits.read(3)? as u32;
    Ok(1 + (1 << count) + bits.read(count)?)
}

/// A prefix code for an alphabet of `size` symbols (3.4, 3.5).
fn read_code(bits: &mut Bits<'_>, size: usize) -> Result<Code> {
    let skipped = bits.read(2)?;
    if skipped == 1 {
        return read_simple_code(bits, size);
    }
    // The lengths of codes for the lengths.
    const ORDER: [usize; 18] = [1, 2, 3, 4, 0, 5, 17, 6, 16, 7, 8, 9, 10, 11, 12, 13, 14, 15];
    // By the next four bits: how many of them are the code, and its value.
    const LENGTHS: [(u32, u8); 16] = [
        (2, 0),
        (2, 4),
        (2, 3),
        (3, 2),
        (2, 0),
        (2, 4),
        (2, 3),
        (4, 1),
        (2, 0),
        (2, 4),
        (2, 3),
        (3, 2),
        (2, 0),
        (2, 4),
        (2, 3),
        (4, 5),
    ];
    let mut lengths = [0u8; 18];
    let (mut space, mut used, mut last) = (32i32, 0, 0);
    for &symbol in &ORDER[skipped..] {
        if space <= 0 {
            break;
        }
        let (count, length) = LENGTHS[(bits.peek() & 15) as usize];
        bits.take(count)?;
        lengths[symbol] = length;
        if length != 0 {
            space -= 32 >> length;
            (used, last) = (used + 1, symbol as u16);
        }
    }
    let code = match (used, space) {
        (1, _) => Code::single(last),
        (_, 0) => Code::new(&lengths),
        _ => return Err(err("the lengths of codes do not fit together")),
    };
    let mut lengths = vec![0u8; size];
    let (mut at, mut space, mut before) = (0, 32_768i32, 8u8);
    // The last repetition: the code for it, and how often.
    let mut repeated = (0, 0);
    while at < size && space > 0 {
        let symbol = code.read(bits)?;
        if symbol < 16 {
            lengths[at] = symbol as u8;
            (at, repeated) = (at + 1, (0, 0));
            if symbol != 0 {
                before = symbol as u8;
                space -= 32_768 >> symbol;
            }
            continue;
        }
        let extra = symbol as u32 - 14;
        let earlier = if repeated.0 == symbol { repeated.1 } else { 0 };
        let start = if earlier > 0 { (earlier - 2) << extra } else { 0 };
        let count = start + 3 + bits.read(extra)?;
        let added = count - earlier;
        if at + added > size {
            return Err(err("too many lengths of codes"));
        }
        repeated = (symbol, count);
        if symbol == 16 {
            lengths[at..at + added].fill(before);
            space -= (added as i32) << (15 - before);
        }
        at += added;
    }
    if space != 0 {
        return Err(err("the lengths of codes do not fit together"));
    }
    Ok(Code::new(&lengths))
}

fn read_simple_code(bits: &mut Bits<'_>, size: usize) -> Result<Code> {
    let width = usize::BITS - (size - 1).leading_zeros();
    let count = bits.read(2)? + 1;
    let mut symbols = [0usize; 4];
    for i in 0..count {
        symbols[i] = bits.read(width)?;
        if symbols[i] >= size || symbols[..i].contains(&symbols[i]) {
            return Err(err("wrong symbol of a code"));
        }
    }
    let lengths: &[u8] = match count {
        1 => return Ok(Code::single(symbols[0] as u16)),
        2 => &[1, 1],
        3 => &[1, 2, 2],
        _ if bits.read(1)? == 1 => &[1, 2, 3, 3],
        _ => &[2; 4],
    };
    let mut all = vec![0; size];
    for (symbol, length) in symbols.iter().zip(lengths) {
        all[*symbol] = *length;
    }
    Ok(Code::new(&all))
}

/// Which code belongs to each context (7.3), and how many codes there are.
fn read_context_map(bits: &mut Bits<'_>, size: usize) -> Result<(Vec<u8>, usize)> {
    let codes = read_count(bits)?;
    let mut map = vec![0u8; size];
    if codes == 1 {
        return Ok((map, codes));
    }
    let longest = if bits.read(1)? == 1 { bits.read(4)? + 1 } else { 0 };
    let code = read_code(bits, codes + longest)?;
    let mut at = 0;
    while at < size {
        let symbol = code.read(bits)?;
        if symbol != 0 && symbol <= longest {
            at += (1 << symbol) + bits.read(symbol as u32)?;
            if at > size {
                return Err(err("a run of contexts is too long"));
            }
            continue;
        }
        map[at] = symbol.saturating_sub(longest) as u8;
        at += 1;
    }
    if bits.read(1)? == 1 {
        // Each number is the place in a list, whose entry then goes to the front.
        let mut list: [u8; 256] = std::array::from_fn(|i| i as u8);
        for entry in &mut map {
            let place = usize::from(*entry);
            *entry = list[place];
            list.copy_within(..place, 1);
            list[0] = *entry;
        }
    }
    Ok((map, codes))
}

fn read_codes(bits: &mut Bits<'_>, count: usize, size: usize) -> Result<Vec<Code>> {
    (0..count).map(|_| read_code(bits, size)).collect()
}

/// The context of a literal after two others, the last one first (7.1).
fn literal_context(mode: usize, last: u8, before: u8) -> usize {
    // What kind of character a byte is.
    const KIND: &[u8; 128] = b"\
        \x00\x00\x00\x00\x00\x00\x00\x00\x00\x04\x04\x00\x00\x04\x00\x00\
        \x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\
        \x08\x0C\x10\x0C\x0C\x14\x0C\x10\x18\x1C\x0C\x0C\x20\x0C\x24\x0C\
        \x2C\x2C\x2C\x2C\x2C\x2C\x2C\x2C\x2C\x2C\x20\x20\x18\x28\x1C\x0C\
        \x0C\x30\x34\x34\x34\x30\x34\x34\x34\x30\x34\x34\x34\x34\x34\x30\
        \x34\x34\x34\x34\x34\x30\x34\x34\x34\x34\x34\x18\x0C\x1C\x0C\x0C\
        \x0C\x38\x3C\x3C\x3C\x38\x3C\x3C\x3C\x38\x3C\x3C\x3C\x3C\x3C\x38\
        \x3C\x3C\x3C\x3C\x3C\x38\x3C\x3C\x3C\x3C\x3C\x18\x0C\x1C\x0C\x00";
    let size = |byte: u8| match byte {
        0 => 0,
        1..=15 => 1,
        16..=63 => 2,
        64..=127 => 3,
        128..=191 => 4,
        192..=239 => 5,
        240..=254 => 6,
        255 => 7,
    };
    match mode {
        0 => usize::from(last & 63),
        1 => usize::from(last >> 2),
        2 => {
            let first = match last {
                0..=127 => KIND[usize::from(last)],
                128..=191 => last & 1,
                _ => 2 + (last & 1),
            };
            let second = match before {
                b'a'..=b'z' => 3,
                b'0'..=b'9' | b'A'..=b'Z' | 224.. => 2,
                33..=126 => 1,
                _ => 0,
            };
            usize::from(first | second)
        }
        _ => size(last) << 3 | size(before),
    }
}

struct Decoder<'a> {
    bits: Bits<'a>,
    out: Vec<u8>,
    /// The last four distances, the latest first.
    recent: [usize; 4],
    max_output: usize,
}

impl Decoder<'_> {
    /// The furthest distance to earlier data (9.1).
    fn window(&mut self) -> Result<usize> {
        let size = if self.bits.read(1)? == 0 {
            16
        } else {
            match self.bits.read(3)? {
                0 => match self.bits.read(3)? {
                    0 => 17,
                    1 => return Err(err("unknown size of the window")),
                    size => 8 + size,
                },
                size => 17 + size,
            }
        };
        Ok((1 << size) - 16)
    }

    /// Reads a meta-block (9.2); returns whether it was the last one.
    fn meta_block(&mut self, window: usize) -> Result<bool> {
        let bits = &mut self.bits;
        let is_last = bits.read(1)? == 1;
        if is_last && bits.read(1)? == 1 {
            bits.align()?;
            return Ok(true);
        }
        let nibbles = match bits.read(2)? {
            3 => {
                if bits.read(1)? != 0 {
                    return Err(err("a reserved bit shall be 0"));
                }
                let mut length = 0;
                let count = bits.read(2)?;
                for i in 0..count {
                    let byte = bits.read(8)?;
                    if byte == 0 && i > 0 && i + 1 == count {
                        return Err(err("a length has too many bytes"));
                    }
                    length |= byte << (8 * i);
                }
                bits.align()?;
                bits.bytes(if count == 0 { 0 } else { length + 1 })?;
                return Ok(is_last);
            }
            count => count + 4,
        };
        let mut length = 0;
        for i in 0..nibbles {
            let nibble = bits.read(4)?;
            if nibble == 0 && i > 3 && i + 1 == nibbles {
                return Err(err("a length has too many digits"));
            }
            length |= nibble << (4 * i);
        }
        length += 1;
        if self.out.len().checked_add(length).is_none_or(|all| all > self.max_output) {
            return Err(Error::new(ErrorKind::LimitExceeded, "Brotli: decoded data exceeds the limit"));
        }
        if !is_last && bits.read(1)? == 1 {
            bits.align()?;
            self.out.extend_from_slice(bits.bytes(length)?);
            return Ok(false);
        }
        self.compressed(length, window)?;
        if is_last {
            self.bits.align()?;
        }
        Ok(is_last)
    }

    fn compressed(&mut self, length: usize, window: usize) -> Result<()> {
        let bits = &mut self.bits;
        let mut literals = Blocks::read(bits)?;
        let mut commands = Blocks::read(bits)?;
        let mut distances = Blocks::read(bits)?;
        let postfix = bits.read(2)? as u32;
        let direct = bits.read(4)? << postfix;
        let modes = (0..literals.types).map(|_| bits.read(2)).collect::<Result<Vec<_>>>()?;
        let (literal_map, count) = read_context_map(bits, 64 * literals.types)?;
        let (distance_map, distance_count) = read_context_map(bits, 4 * distances.types)?;
        let literal_codes = read_codes(bits, count, 256)?;
        let command_codes = read_codes(bits, commands.types, 704)?;
        let distance_codes = read_codes(bits, distance_count, 16 + direct + (48 << postfix))?;
        let end = self.out.len() + length;
        while self.out.len() < end {
            let kind = commands.next(bits)?;
            let symbol = command_codes[kind].read(bits)?;
            let (insert, copy) = command_lengths(symbol, bits)?;
            if insert > end - self.out.len() {
                return Err(err("too many literals"));
            }
            for _ in 0..insert {
                let kind = literals.next(bits)?;
                let last = |i: usize| self.out.len().checked_sub(i).map_or(0, |at| self.out[at]);
                let context = literal_context(modes[kind], last(1), last(2));
                let code = usize::from(literal_map[64 * kind + context]);
                self.out.push(literal_codes[code].read(bits)? as u8);
            }
            let left = end - self.out.len();
            if left == 0 {
                break;
            }
            let furthest = window.min(self.out.len());
            let (distance, is_repeated) = if symbol < 128 {
                (self.recent[0], true)
            } else {
                let kind = distances.next(bits)?;
                let context = (copy - 2).min(3);
                let code = &distance_codes[usize::from(distance_map[4 * kind + context])];
                let symbol = code.read(bits)?;
                (read_distance(symbol, &self.recent, postfix, direct, bits)?, symbol == 0)
            };
            if distance > furthest {
                add_word(&mut self.out, copy, distance - furthest - 1, left)?;
                continue;
            }
            if copy > left {
                return Err(err("a copy is too long"));
            }
            if !is_repeated {
                self.recent = [distance, self.recent[0], self.recent[1], self.recent[2]];
            }
            let start = self.out.len() - distance;
            if distance >= copy {
                self.out.extend_from_within(start..start + copy);
            } else {
                for i in start..start + copy {
                    self.out.push(self.out[i]);
                }
            }
        }
        Ok(())
    }
}

/// How many literals follow, and how long the copy after them is (5).
fn command_lengths(symbol: usize, bits: &mut Bits<'_>) -> Result<(usize, usize)> {
    const INSERT: [(u16, u8); 24] = [
        (0, 0),
        (1, 0),
        (2, 0),
        (3, 0),
        (4, 0),
        (5, 0),
        (6, 1),
        (8, 1),
        (10, 2),
        (14, 2),
        (18, 3),
        (26, 3),
        (34, 4),
        (50, 4),
        (66, 5),
        (98, 5),
        (130, 6),
        (194, 7),
        (322, 8),
        (578, 9),
        (1090, 10),
        (2114, 12),
        (6210, 14),
        (22594, 24),
    ];
    const COPY: [(u16, u8); 24] = [
        (2, 0),
        (3, 0),
        (4, 0),
        (5, 0),
        (6, 0),
        (7, 0),
        (8, 0),
        (9, 0),
        (10, 1),
        (12, 1),
        (14, 2),
        (18, 2),
        (22, 3),
        (30, 3),
        (38, 4),
        (54, 4),
        (70, 5),
        (102, 5),
        (134, 6),
        (198, 7),
        (326, 8),
        (582, 9),
        (1094, 10),
        (2118, 24),
    ];
    // Where the codes of each group of 64 symbols begin.
    const GROUPS: [(usize, usize); 11] =
        [(0, 0), (0, 8), (0, 0), (0, 8), (8, 0), (8, 8), (0, 16), (16, 0), (8, 16), (16, 8), (16, 16)];
    let (insert, copy) = GROUPS[symbol / 64];
    let (insert, insert_extra) = INSERT[insert + (symbol / 8) % 8];
    let (copy, copy_extra) = COPY[copy + symbol % 8];
    let insert = usize::from(insert) + bits.read(u32::from(insert_extra))?;
    Ok((insert, usize::from(copy) + bits.read(u32::from(copy_extra))?))
}

/// The distance of a symbol (4).
fn read_distance(
    symbol: usize,
    recent: &[usize; 4],
    postfix: u32,
    direct: usize,
    bits: &mut Bits<'_>,
) -> Result<usize> {
    const NEAR: [isize; 6] = [-1, 1, -2, 2, -3, 3];
    if symbol < 4 {
        return Ok(recent[symbol]);
    }
    if symbol < 16 {
        let distance = recent[(symbol - 4) / 6].checked_add_signed(NEAR[(symbol - 4) % 6]);
        return distance.filter(|distance| *distance > 0).ok_or_else(|| err("a distance shall be positive"));
    }
    let Some(number) = (symbol - 16).checked_sub(direct) else { return Ok(symbol - 15) };
    let high = number >> postfix;
    let count = 1 + (high >> 1);
    let offset = ((2 + (high & 1)) << count) - 4 + bits.read(count as u32)?;
    Ok((offset << postfix) + (number & ((1 << postfix) - 1)) + direct + 1)
}

/// How a word of the dictionary is changed.
#[derive(Clone, Copy)]
enum Change {
    /// Without so many bytes at the beginning.
    First(usize),
    /// Without so many at the end.
    Last(usize),
    /// The first letter as a capital.
    Capital,
    /// All letters as capitals.
    Capitals,
}

/// What stands before a word, how it is changed, and what stands after it
/// (appendix B).
#[rustfmt::skip]
const TRANSFORMATIONS: [(&str, Change, &str); 121] = {
    use Change::{Capital, Capitals, First, Last};
    const SAME: Change = Last(0);
    [
        ("", SAME, ""), ("", SAME, " "), (" ", SAME, " "), ("", First(1), ""), ("", Capital, " "),
        ("", SAME, " the "), (" ", SAME, ""), ("s ", SAME, " "), ("", SAME, " of "), ("", Capital, ""),
        ("", SAME, " and "), ("", First(2), ""), ("", Last(1), ""), (", ", SAME, " "), ("", SAME, ", "),
        (" ", Capital, " "), ("", SAME, " in "), ("", SAME, " to "), ("e ", SAME, " "), ("", SAME, "\""),
        ("", SAME, "."), ("", SAME, "\">"), ("", SAME, "\n"), ("", Last(3), ""), ("", SAME, "]"),
        ("", SAME, " for "), ("", First(3), ""), ("", Last(2), ""), ("", SAME, " a "), ("", SAME, " that "),
        (" ", Capital, ""), ("", SAME, ". "), (".", SAME, ""), (" ", SAME, ", "), ("", First(4), ""),
        ("", SAME, " with "), ("", SAME, "'"), ("", SAME, " from "), ("", SAME, " by "), ("", First(5), ""),
        ("", First(6), ""), (" the ", SAME, ""), ("", Last(4), ""), ("", SAME, ". The "), ("", Capitals, ""),
        ("", SAME, " on "), ("", SAME, " as "), ("", SAME, " is "), ("", Last(7), ""), ("", Last(1), "ing "),
        ("", SAME, "\n\t"), ("", SAME, ":"), (" ", SAME, ". "), ("", SAME, "ed "), ("", First(9), ""),
        ("", First(7), ""), ("", Last(6), ""), ("", SAME, "("), ("", Capital, ", "), ("", Last(8), ""),
        ("", SAME, " at "), ("", SAME, "ly "), (" the ", SAME, " of "), ("", Last(5), ""), ("", Last(9), ""),
        (" ", Capital, ", "), ("", Capital, "\""), (".", SAME, "("), ("", Capitals, " "), ("", Capital, "\">"),
        ("", SAME, "=\""), (" ", SAME, "."), (".com/", SAME, ""), (" the ", SAME, " of the "), ("", Capital, "'"),
        ("", SAME, ". This "), ("", SAME, ","), (".", SAME, " "), ("", Capital, "("), ("", Capital, "."),
        ("", SAME, " not "), (" ", SAME, "=\""), ("", SAME, "er "), (" ", Capitals, " "), ("", SAME, "al "),
        (" ", Capitals, ""), ("", SAME, "='"), ("", Capitals, "\""), ("", Capital, ". "), (" ", SAME, "("),
        ("", SAME, "ful "), (" ", Capital, ". "), ("", SAME, "ive "), ("", SAME, "less "), ("", Capitals, "'"),
        ("", SAME, "est "), (" ", Capital, "."), ("", Capitals, "\">"), (" ", SAME, "='"), ("", Capital, ","),
        ("", SAME, "ize "), ("", Capitals, "."), ("\u{A0}", SAME, ""), (" ", SAME, ","), ("", Capital, "=\""),
        ("", Capitals, "=\""), ("", SAME, "ous "), ("", Capitals, ", "), ("", Capital, "='"), (" ", Capital, ","),
        (" ", Capitals, "=\""), (" ", Capitals, ", "), ("", Capitals, ","), ("", Capitals, "("), ("", Capitals, ". "),
        (" ", Capitals, "."), ("", Capitals, "='"), (" ", Capitals, ". "), (" ", Capital, "=\""), (" ", Capitals, "='"),
        (" ", Capital, "='"),
    ]
};

/// Adds a word of the dictionary (8) of which not more than `left` bytes may be
/// there.
fn add_word(out: &mut Vec<u8>, length: usize, number: usize, left: usize) -> Result<()> {
    let bits = WORD_BITS.get(length).copied().filter(|bits| *bits != 0);
    let bits = bits.ok_or_else(|| err("a distance is too large"))?;
    let first: usize = (0..length).map(|l| if WORD_BITS[l] == 0 { 0 } else { l << WORD_BITS[l] }).sum();
    let at = first + length * (number & ((1 << bits) - 1));
    let transformation = TRANSFORMATIONS.get(number >> bits);
    let &(before, change, after) = transformation.ok_or_else(|| err("a distance is too large"))?;
    let word = &DICTIONARY[at..at + length];
    let start = out.len();
    out.extend_from_slice(before.as_bytes());
    let word_at = out.len();
    out.extend_from_slice(match change {
        Change::First(count) => &word[count.min(length)..],
        Change::Last(count) => &word[..length.saturating_sub(count)],
        Change::Capital | Change::Capitals => word,
    });
    if matches!(change, Change::Capital | Change::Capitals) {
        let word = &mut out[word_at..];
        let mut at = 0;
        while at < length {
            at += capital(&mut word[at..]);
            if matches!(change, Change::Capital) {
                break;
            }
        }
    }
    out.extend_from_slice(after.as_bytes());
    if out.len() - start > left {
        return Err(err("a word is too long"));
    }
    Ok(())
}

/// Makes the first character a capital in the simple way of the standard, and
/// returns its length.
fn capital(word: &mut [u8]) -> usize {
    let (place, bits, length) = match word.first() {
        Some(b'a'..=b'z') => (0, 32, 1),
        Some(0..=191) | None => return 1,
        Some(192..=223) => (1, 32, 2),
        Some(224..) => (2, 5, 3),
    };
    if let Some(byte) = word.get_mut(place) {
        *byte ^= bits;
    }
    length
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_data_and_no_data() {
        // The last meta-block is empty.
        assert_eq!(decode_brotli(&[0x06], 10).unwrap(), b"");
        // A stored block of five bytes: 0, 00, 0x0004, 1, and the empty one.
        assert_eq!(decode_brotli(b"\x40\x00\x10Hello\x03", 10).unwrap(), b"Hello");
        let error = decode_brotli(b"\x40\x00\x10Hello\x03", 4).unwrap_err();
        assert_eq!(error.kind, ErrorKind::LimitExceeded);
    }

    #[test]
    fn faulty_data() {
        assert!(decode_brotli(&[], 10).is_err());
        // An unknown window, bits that are left over, data that end.
        assert!(decode_brotli(&[0x11], 10).is_err());
        assert!(decode_brotli(&[0x86], 10).is_err());
        assert!(decode_brotli(b"\x40\x00\x10Hell", 10).is_err());
    }

    #[test]
    fn capitals() {
        let change = |text: &str| {
            let mut bytes = text.as_bytes().to_vec();
            let length = capital(&mut bytes);
            (String::from_utf8(bytes).unwrap(), length)
        };
        assert_eq!(change("time"), ("Time".into(), 1));
        assert_eq!(change("1a"), ("1a".into(), 1));
        assert_eq!(change("\u{436}"), ("\u{416}".into(), 2));
    }
}
