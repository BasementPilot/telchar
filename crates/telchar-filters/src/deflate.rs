//! Deflate compressor (RFC 1951) with zlib wrapper (RFC 1950) for FlateDecode.
//!
//! LZ77 with hash chains and one-step lazy matching, length-limited Huffman
//! codes built with the package-merge algorithm, and per-block selection of
//! the smallest of stored, fixed and dynamic encodings.

use crate::inflate::{CLEN_ORDER, DIST_BASE, DIST_EXTRA, LENGTH_BASE, LENGTH_EXTRA, adler32};

const WINDOW: usize = 32 * 1024;
const MIN_MATCH: usize = 3;
const MAX_MATCH: usize = 258;
const HASH_BITS: u32 = 15;
// 65535 symbols: an all-literal block fits exactly one stored block.
const BLOCK_SYMBOLS: usize = 65_535;

/// Compression effort.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// Stored blocks only (no compression).
    Store,
    /// Short hash chains.
    Fast,
    /// Balanced (default).
    Default,
    /// Long hash chains.
    Best,
}

impl Level {
    fn chain(self) -> usize {
        match self {
            Self::Store => 0,
            Self::Fast => 8,
            Self::Default => 128,
            Self::Best => 1024,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Symbol {
    Literal(u8),
    Match { length: u16, distance: u16 },
}

struct BitWriter {
    out: Vec<u8>,
    buf: u64,
    count: u32,
}

impl BitWriter {
    fn new(out: Vec<u8>) -> Self {
        Self { out, buf: 0, count: 0 }
    }

    fn put(&mut self, value: u32, n: u32) {
        self.buf |= u64::from(value) << self.count;
        self.count += n;
        while self.count >= 8 {
            self.out.push(self.buf as u8);
            self.buf >>= 8;
            self.count -= 8;
        }
    }

    /// Writes a Huffman code (stored MSB-first in the bit stream).
    fn code(&mut self, code: u16, len: u8) {
        let reversed = (u32::from(code).reverse_bits()) >> (32 - u32::from(len));
        self.put(reversed, u32::from(len));
    }

    fn align(&mut self) {
        if self.count > 0 {
            self.out.push(self.buf as u8);
            self.buf = 0;
            self.count = 0;
        }
    }

    fn bit_len(&self) -> usize {
        self.out.len() * 8 + self.count as usize
    }
}

/// Compresses `data` as a zlib stream (RFC 1950) suitable for FlateDecode.
#[must_use]
pub fn encode_zlib(data: &[u8], level: Level) -> Vec<u8> {
    // CMF 0x78: deflate, 32 KiB window. FLG 0x9C: default level, check bits.
    let mut out = vec![0x78, 0x9C];
    let deflated = deflate(data, level);
    out.extend_from_slice(&deflated);
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

/// Compresses `data` as raw deflate data (RFC 1951).
#[must_use]
pub fn deflate(data: &[u8], level: Level) -> Vec<u8> {
    let mut w = BitWriter::new(Vec::with_capacity(data.len() / 2 + 16));
    if level == Level::Store || data.is_empty() {
        write_stored(&mut w, data, true);
        w.align();
        return w.out;
    }
    let symbols = lz77(data, level.chain());
    let mut sym_start = 0;
    let mut byte_start = 0;
    while sym_start < symbols.len() {
        let sym_end = (sym_start + BLOCK_SYMBOLS).min(symbols.len());
        let block = &symbols[sym_start..sym_end];
        let byte_len: usize = block
            .iter()
            .map(|s| match s {
                Symbol::Literal(_) => 1,
                Symbol::Match { length, .. } => usize::from(*length),
            })
            .sum();
        let last = sym_end == symbols.len();
        write_block(&mut w, block, &data[byte_start..byte_start + byte_len], last);
        sym_start = sym_end;
        byte_start += byte_len;
    }
    w.align();
    w.out
}

fn hash(data: &[u8], i: usize) -> usize {
    let v = (u32::from(data[i]) << 16) | (u32::from(data[i + 1]) << 8) | u32::from(data[i + 2]);
    (v.wrapping_mul(2_654_435_761) >> (32 - HASH_BITS)) as usize
}

/// How many bytes at the start of both are equal. `b` is not longer.
fn common_length(a: &[u8], b: &[u8]) -> usize {
    let (left, right) = (a.as_chunks::<8>().0, b.as_chunks::<8>().0);
    for (i, (x, y)) in left.iter().zip(right).enumerate() {
        let difference = u64::from_le_bytes(*x) ^ u64::from_le_bytes(*y);
        if difference != 0 {
            return i * 8 + (difference.trailing_zeros() / 8) as usize;
        }
    }
    let done = right.len() * 8;
    done + a[done..].iter().zip(&b[done..]).take_while(|(x, y)| x == y).count()
}

/// The last positions of each hash, and for each position in the window how
/// far away the one before it is (0 for none).
struct Chains {
    head: Vec<usize>,
    back: Vec<u16>,
}

impl Chains {
    fn insert(&mut self, data: &[u8], i: usize) {
        if i + MIN_MATCH <= data.len() {
            let head = &mut self.head[hash(data, i)];
            // Positions count from 1 here, 0 is none.
            self.back[i % WINDOW] = if *head == 0 { 0 } else { u16::try_from(i + 1 - *head).unwrap_or(0) };
            *head = i + 1;
        }
    }

    /// The nearest of the longest matches with more than `known` bytes.
    fn find(&self, data: &[u8], i: usize, known: usize, max_chain: usize) -> (usize, usize) {
        if i + MIN_MATCH > data.len() {
            return (0, 0);
        }
        let current = &data[i..data.len().min(i + MAX_MATCH)];
        let (mut best, mut best_distance) = (known.max(MIN_MATCH - 1), 0);
        let head = self.head[hash(data, i)];
        if head == 0 || best >= current.len() {
            return (0, 0);
        }
        let mut distance = i + 1 - head;
        for _ in 0..max_chain {
            if distance > WINDOW {
                break;
            }
            let candidate = &data[i - distance..];
            // A longer match has the same bytes around the end of the best one.
            if candidate[best - 1..=best] == current[best - 1..=best] {
                let length = common_length(candidate, current);
                if length > best {
                    (best, best_distance) = (length, distance);
                    if length == current.len() {
                        break;
                    }
                }
            }
            match self.back[(i - distance) % WINDOW] {
                0 => break,
                step => distance += usize::from(step),
            }
        }
        if best_distance == 0 { (0, 0) } else { (best, best_distance) }
    }
}

fn lz77(data: &[u8], max_chain: usize) -> Vec<Symbol> {
    let n = data.len();
    let mut chains = Chains { head: vec![0; 1 << HASH_BITS], back: vec![0; WINDOW] };
    let mut out = Vec::with_capacity(n / 2);
    let mut i = 0;
    let mut found = None;
    while i < n {
        let (len, dist) = found.take().unwrap_or_else(|| chains.find(data, i, 0, max_chain));
        chains.insert(data, i);
        if len == 0 {
            out.push(Symbol::Literal(data[i]));
            i += 1;
            continue;
        }
        // Lazy matching: prefer a longer match starting at the next byte.
        if len < 32 {
            let next = chains.find(data, i + 1, len, max_chain);
            if next.0 > len {
                out.push(Symbol::Literal(data[i]));
                i += 1;
                found = Some(next);
                continue;
            }
        }
        out.push(Symbol::Match { length: len as u16, distance: dist as u16 });
        for k in i + 1..i + len {
            chains.insert(data, k);
        }
        i += len;
    }
    out
}

fn length_code(length: u16) -> (usize, u32, u32) {
    let i = LENGTH_BASE.iter().rposition(|&b| b <= length).unwrap_or(0);
    (257 + i, u32::from(LENGTH_EXTRA[i]), u32::from(length - LENGTH_BASE[i]))
}

fn dist_code(distance: u16) -> (usize, u32, u32) {
    let i = DIST_BASE.iter().rposition(|&b| b <= distance).unwrap_or(0);
    (i, u32::from(DIST_EXTRA[i]), u32::from(distance - DIST_BASE[i]))
}

/// Package-merge: optimal code lengths with a maximum length `limit`.
#[must_use]
pub(crate) fn code_lengths(freqs: &[u32], limit: usize) -> Vec<u8> {
    let mut lengths = vec![0u8; freqs.len()];
    let mut leaves: Vec<(u64, usize)> =
        freqs.iter().enumerate().filter(|&(_, &f)| f > 0).map(|(s, &f)| (u64::from(f), s)).collect();
    match leaves.len() {
        0 => return lengths,
        1 => {
            lengths[leaves[0].1] = 1;
            return lengths;
        }
        _ => {}
    }
    leaves.sort_unstable();
    // For each round, the items in order of weight: leaves (true) and pairs of
    // items of the round before. Leaves come first if weights are equal.
    let mut rounds = vec![vec![true; leaves.len()]];
    let mut weights: Vec<u64> = leaves.iter().map(|l| l.0).collect();
    for _ in 1..limit {
        let mut packages = weights.as_chunks::<2>().0.iter().map(|[a, b]| a + b).peekable();
        let mut rest = leaves.iter().map(|l| l.0).peekable();
        let (mut merged, mut kinds) = (Vec::new(), Vec::new());
        loop {
            let is_leaf = match (rest.peek(), packages.peek()) {
                (Some(leaf), Some(package)) => leaf <= package,
                (Some(_), None) => true,
                (None, Some(_)) => false,
                (None, None) => break,
            };
            merged.extend(if is_leaf { rest.next() } else { packages.next() });
            kinds.push(is_leaf);
        }
        weights = merged;
        rounds.push(kinds);
    }
    let mut taken = 2 * leaves.len() - 2;
    for kinds in rounds.iter().rev() {
        let count = kinds.iter().take(taken).filter(|is_leaf| **is_leaf).count();
        for (_, symbol) in &leaves[..count] {
            lengths[*symbol] += 1;
        }
        taken = 2 * (taken.min(kinds.len()) - count);
    }
    lengths
}

/// Canonical codes from lengths (RFC 1951 3.2.2).
fn canonical_codes(lengths: &[u8]) -> Vec<u16> {
    let mut bl_count = [0u16; 16];
    for &l in lengths {
        bl_count[usize::from(l)] += 1;
    }
    bl_count[0] = 0;
    let mut next = [0u16; 16];
    let mut code = 0u16;
    for bits in 1..16 {
        code = (code + bl_count[bits - 1]) << 1;
        next[bits] = code;
    }
    lengths
        .iter()
        .map(|&l| {
            if l == 0 {
                0
            } else {
                let c = next[usize::from(l)];
                next[usize::from(l)] += 1;
                c
            }
        })
        .collect()
}

fn fixed_lengths() -> (Vec<u8>, Vec<u8>) {
    let mut lit = vec![0u8; 288];
    lit[..144].fill(8);
    lit[144..256].fill(9);
    lit[256..280].fill(7);
    lit[280..].fill(8);
    (lit, vec![5u8; 30])
}

/// Run-length encodes code lengths with symbols 16, 17, 18 (RFC 1951 3.2.7).
fn rle_lengths(lengths: &[u8]) -> Vec<(u8, u8)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < lengths.len() {
        let l = lengths[i];
        let run = lengths[i..].iter().take_while(|&&x| x == l).count();
        if l == 0 && run >= 3 {
            let r = run.min(138);
            out.push(if r <= 10 { (17, (r - 3) as u8) } else { (18, (r - 11) as u8) });
            i += r;
        } else if l != 0 && run >= 4 {
            out.push((l, 0));
            let r = (run - 1).min(6);
            out.push((16, (r - 3) as u8));
            i += 1 + r;
        } else {
            out.push((l, 0));
            i += 1;
        }
    }
    out
}

fn write_stored(w: &mut BitWriter, data: &[u8], last: bool) {
    let mut chunks = data.chunks(65_535).peekable();
    if data.is_empty() {
        w.put(u32::from(last), 1);
        w.put(0, 2);
        w.align();
        w.put(0, 16);
        w.put(0xFFFF, 16);
        return;
    }
    while let Some(chunk) = chunks.next() {
        let final_chunk = last && chunks.peek().is_none();
        w.put(u32::from(final_chunk), 1);
        w.put(0, 2);
        w.align();
        let len = chunk.len() as u32;
        w.put(len, 16);
        w.put(!len & 0xFFFF, 16);
        w.out.extend_from_slice(chunk);
    }
}

fn write_symbols(w: &mut BitWriter, block: &[Symbol], lit: &[u8], dist: &[u8]) {
    let lit_codes = canonical_codes(lit);
    let dist_codes = canonical_codes(dist);
    for s in block {
        match *s {
            Symbol::Literal(b) => w.code(lit_codes[usize::from(b)], lit[usize::from(b)]),
            Symbol::Match { length, distance } => {
                let (sym, extra, value) = length_code(length);
                w.code(lit_codes[sym], lit[sym]);
                w.put(value, extra);
                let (dsym, dextra, dvalue) = dist_code(distance);
                w.code(dist_codes[dsym], dist[dsym]);
                w.put(dvalue, dextra);
            }
        }
    }
    w.code(lit_codes[256], lit[256]);
}

fn write_block(w: &mut BitWriter, block: &[Symbol], raw: &[u8], last: bool) {
    let mut lit_freq = vec![0u32; 286];
    let mut dist_freq = vec![0u32; 30];
    for s in block {
        match *s {
            Symbol::Literal(b) => lit_freq[usize::from(b)] += 1,
            Symbol::Match { length, distance } => {
                lit_freq[length_code(length).0] += 1;
                dist_freq[dist_code(distance).0] += 1;
            }
        }
    }
    lit_freq[256] = 1;
    // Keep at least two distance codes so every decoder accepts the code.
    for f in dist_freq.iter_mut().take(2) {
        *f = (*f).max(1);
    }
    let lit_len = code_lengths(&lit_freq, 15);
    let dist_len = code_lengths(&dist_freq, 15);
    let hlit = lit_len.iter().rposition(|&l| l != 0).map_or(257, |p| (p + 1).max(257));
    let hdist = dist_len.iter().rposition(|&l| l != 0).map_or(1, |p| p + 1);
    let mut all = lit_len[..hlit].to_vec();
    all.extend_from_slice(&dist_len[..hdist]);
    let rle = rle_lengths(&all);
    let mut clen_freq = vec![0u32; 19];
    for &(sym, _) in &rle {
        clen_freq[usize::from(sym)] += 1;
    }
    let clen_len = code_lengths(&clen_freq, 7);
    let hclen = CLEN_ORDER.iter().rposition(|&i| clen_len[i] != 0).map_or(4, |p| (p + 1).max(4));

    // Estimate sizes in bits.
    let body_bits = |lit: &[u8], dist: &[u8]| -> usize {
        let mut bits = usize::from(lit[256]);
        for s in block {
            bits += match *s {
                Symbol::Literal(b) => usize::from(lit[usize::from(b)]),
                Symbol::Match { length, distance } => {
                    let (sym, extra, _) = length_code(length);
                    let (dsym, dextra, _) = dist_code(distance);
                    usize::from(lit[sym]) + extra as usize + usize::from(dist[dsym]) + dextra as usize
                }
            };
        }
        bits
    };
    let header_bits = 14
        + 3 * hclen
        + rle
            .iter()
            .map(|&(s, _)| {
                usize::from(clen_len[usize::from(s)])
                    + match s {
                        16 => 2,
                        17 => 3,
                        18 => 7,
                        _ => 0,
                    }
            })
            .sum::<usize>();
    let dynamic = 3 + header_bits + body_bits(&lit_len, &dist_len);
    let (fixed_lit, fixed_dist) = fixed_lengths();
    let fixed = 3 + body_bits(&fixed_lit, &fixed_dist);
    let stored = (raw.len() + 5 * raw.len().div_ceil(65_535).max(1)) * 8 + 7;

    if stored <= dynamic && stored <= fixed {
        write_stored(w, raw, last);
    } else if fixed <= dynamic {
        w.put(u32::from(last), 1);
        w.put(1, 2);
        write_symbols(w, block, &fixed_lit, &fixed_dist);
    } else {
        let before = w.bit_len();
        w.put(u32::from(last), 1);
        w.put(2, 2);
        w.put((hlit - 257) as u32, 5);
        w.put((hdist - 1) as u32, 5);
        w.put((hclen - 4) as u32, 4);
        for &i in &CLEN_ORDER[..hclen] {
            w.put(u32::from(clen_len[i]), 3);
        }
        let clen_codes = canonical_codes(&clen_len);
        for &(sym, extra) in &rle {
            let s = usize::from(sym);
            w.code(clen_codes[s], clen_len[s]);
            match sym {
                16 => w.put(u32::from(extra), 2),
                17 => w.put(u32::from(extra), 3),
                18 => w.put(u32::from(extra), 7),
                _ => {}
            }
        }
        write_symbols(w, block, &lit_len, &dist_len);
        debug_assert_eq!(w.bit_len() - before, dynamic);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inflate::{decode_zlib, inflate};

    const LIMIT: usize = 1 << 30;

    fn sample_inputs() -> Vec<Vec<u8>> {
        let text = b"Telchar writes PDF 2.0 files. ".repeat(500);
        let mut lcg = 1u32;
        let noise: Vec<u8> = (0..70_000)
            .map(|_| {
                lcg = lcg.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (lcg >> 24) as u8
            })
            .collect();
        let skewed: Vec<u8> = noise.iter().map(|b| b % 5).collect();
        vec![
            Vec::new(),
            vec![0],
            b"a".to_vec(),
            b"abcabcabcabc".to_vec(),
            vec![0u8; 300_000],
            text,
            noise,
            skewed,
            (0..=255u8).collect(),
        ]
    }

    #[test]
    fn round_trip_all_levels() {
        for data in sample_inputs() {
            for level in [Level::Store, Level::Fast, Level::Default, Level::Best] {
                let z = encode_zlib(&data, level);
                assert_eq!(decode_zlib(&z, LIMIT).unwrap(), data, "len {} {level:?}", data.len());
            }
        }
    }

    #[test]
    fn compresses_redundant_data() {
        let zeros = vec![0u8; 300_000];
        assert!(encode_zlib(&zeros, Level::Default).len() < 1000);
        let text = b"Telchar writes PDF 2.0 files. ".repeat(500);
        assert!(encode_zlib(&text, Level::Default).len() < 200);
    }

    #[test]
    fn incompressible_data_does_not_expand_much() {
        let noise = &sample_inputs()[6];
        let z = encode_zlib(noise, Level::Default);
        // 7.4.4.1 NOTE 2: Flate expands its input by no more than 11 bytes or
        // a factor of 1.003, whichever is larger.
        let bound = (noise.len() + 11).max((noise.len() as f64 * 1.003) as usize);
        assert!(z.len() <= bound, "{} vs bound {bound}", z.len());
    }

    #[test]
    fn package_merge_respects_limit_and_kraft() {
        // Fibonacci frequencies force long codes without a limit.
        let mut freqs = vec![1u32, 1];
        for i in 2..30 {
            let next = freqs[i - 1] + freqs[i - 2];
            freqs.push(next);
        }
        for limit in [7usize, 15] {
            let lengths = code_lengths(&freqs, limit);
            assert!(lengths.iter().all(|&l| usize::from(l) <= limit && l > 0));
            let kraft: f64 = lengths.iter().map(|&l| 2f64.powi(-i32::from(l))).sum();
            assert!((kraft - 1.0).abs() < 1e-12, "complete code, kraft {kraft}");
        }
        assert_eq!(code_lengths(&[0, 5, 0], 15), vec![0, 1, 0]);
        assert_eq!(code_lengths(&[3, 3], 15), vec![1, 1]);
    }

    #[test]
    fn raw_deflate_consumes_exact_length() {
        let data = b"hello hello hello hello".to_vec();
        let mut d = deflate(&data, Level::Default);
        let len = d.len();
        d.extend_from_slice(b"trailing");
        let (out, used) = inflate(&d, LIMIT).unwrap();
        assert_eq!(out, data);
        assert_eq!(used, len);
    }

    /// The search before matches were compared eight bytes at a time.
    fn old_lz77(data: &[u8], max_chain: usize) -> Vec<Symbol> {
        let n = data.len();
        let mut head = vec![usize::MAX; 1 << HASH_BITS];
        let mut prev = vec![usize::MAX; WINDOW];
        let mut out = Vec::with_capacity(n / 2);
        let insert = |head: &mut [usize], prev: &mut [usize], i: usize| {
            if i + MIN_MATCH <= n {
                let h = hash(data, i);
                prev[i % WINDOW] = head[h];
                head[h] = i;
            }
        };
        let find = |head: &[usize], prev: &[usize], i: usize| -> (usize, usize) {
            if i + MIN_MATCH > n {
                return (0, 0);
            }
            let max_len = MAX_MATCH.min(n - i);
            let (mut best_len, mut best_dist) = (0, 0);
            let mut candidate = head[hash(data, i)];
            let mut chain = max_chain;
            while candidate != usize::MAX && candidate < i && i - candidate <= WINDOW && chain > 0 {
                if data[candidate + best_len.min(max_len - 1)] == data[i + best_len.min(max_len - 1)] {
                    let len = data[candidate..].iter().zip(&data[i..i + max_len]).take_while(|(a, b)| a == b).count();
                    if len > best_len {
                        best_len = len;
                        best_dist = i - candidate;
                        if len == max_len {
                            break;
                        }
                    }
                }
                let next = prev[candidate % WINDOW];
                if next == usize::MAX || next >= candidate {
                    break;
                }
                candidate = next;
                chain -= 1;
            }
            if best_len >= MIN_MATCH { (best_len, best_dist) } else { (0, 0) }
        };
        let mut i = 0;
        while i < n {
            let (len, dist) = find(&head, &prev, i);
            if len == 0 {
                out.push(Symbol::Literal(data[i]));
                insert(&mut head, &mut prev, i);
                i += 1;
                continue;
            }
            // Lazy matching: prefer a longer match starting at the next byte.
            insert(&mut head, &mut prev, i);
            let (next_len, _) = if len < 32 { find(&head, &prev, i + 1) } else { (0, 0) };
            if next_len > len {
                out.push(Symbol::Literal(data[i]));
                i += 1;
                continue;
            }
            out.push(Symbol::Match { length: len as u16, distance: dist as u16 });
            for k in i + 1..i + len {
                insert(&mut head, &mut prev, k);
            }
            i += len;
        }
        out
    }

    /// Package-merge before the items were counted instead of copied.
    fn old_code_lengths(freqs: &[u32], limit: usize) -> Vec<u8> {
        let mut lengths = vec![0u8; freqs.len()];
        let mut leaves: Vec<(u64, usize)> =
            freqs.iter().enumerate().filter(|&(_, &f)| f > 0).map(|(s, &f)| (u64::from(f), s)).collect();
        match leaves.len() {
            0 => return lengths,
            1 => {
                lengths[leaves[0].1] = 1;
                return lengths;
            }
            _ => {}
        }
        leaves.sort_unstable();
        // Each item: weight and the leaf symbols it contains (with multiplicity).
        let leaf_items: Vec<(u64, Vec<usize>)> = leaves.iter().map(|&(w, s)| (w, vec![s])).collect();
        let mut current = leaf_items.clone();
        for _ in 1..limit {
            let mut packages = Vec::with_capacity(current.len() / 2);
            for pair in current.as_chunks::<2>().0 {
                let mut syms = pair[0].1.clone();
                syms.extend_from_slice(&pair[1].1);
                packages.push((pair[0].0 + pair[1].0, syms));
            }
            // Merge leaves and packages by weight (stable: leaves first on ties).
            let mut merged = Vec::with_capacity(leaf_items.len() + packages.len());
            let (mut a, mut b) = (0, 0);
            while a < leaf_items.len() || b < packages.len() {
                if b >= packages.len() || (a < leaf_items.len() && leaf_items[a].0 <= packages[b].0) {
                    merged.push(leaf_items[a].clone());
                    a += 1;
                } else {
                    merged.push(packages[b].clone());
                    b += 1;
                }
            }
            current = merged;
        }
        for item in current.iter().take(2 * leaves.len() - 2) {
            for &s in &item.1 {
                lengths[s] += 1;
            }
        }
        lengths
    }

    fn pseudo_random(seed: u32, len: usize, modulus: u8) -> Vec<u8> {
        let mut state = seed;
        (0..len)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((state >> 24) as u8) % modulus.max(1)
            })
            .collect()
    }

    #[test]
    fn matches_are_the_same_as_before() {
        let mut inputs = sample_inputs();
        // Content streams, repeats near the end of the window, and long runs
        // after different data.
        inputs.push(b"BT /F1 12 Tf 72 712 Td (Telchar) Tj ET\nq 1 0 0 1 0 0 cm 0 0 m 10 10 l S Q\n".repeat(3000));
        let mut far = pseudo_random(7, 40_000, 255);
        far.extend_from_within(..WINDOW - 20);
        far.extend_from_within(5..20_000);
        inputs.push(far);
        let mut runs = pseudo_random(9, 5000, 3);
        runs.extend([b'x'; 1000]);
        runs.extend(pseudo_random(11, 5000, 16));
        inputs.push(runs);
        for data in &inputs {
            for level in [Level::Fast, Level::Default, Level::Best] {
                assert_eq!(lz77(data, level.chain()), old_lz77(data, level.chain()), "len {} {level:?}", data.len());
            }
        }
    }

    #[test]
    fn code_lengths_are_the_same_as_before() {
        for seed in 0..300u32 {
            let len = 2 + (seed as usize * 7) % 290;
            let freqs: Vec<u32> = pseudo_random(seed, len, 255)
                .iter()
                .map(|&b| if b % 5 == 0 { 0 } else { u32::from(b).pow(seed % 4) })
                .collect();
            for limit in [7, 15] {
                if freqs.iter().filter(|&&f| f > 0).count() <= 1 << limit {
                    assert_eq!(code_lengths(&freqs, limit), old_code_lengths(&freqs, limit), "seed {seed}");
                }
            }
        }
    }
}
