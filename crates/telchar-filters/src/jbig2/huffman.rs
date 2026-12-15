//! Huffman tables for numbers (ITU-T T.88, Annex B).

use super::{Reader, bad};
use crate::bits::BitReader;
use telchar_syntax::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Range,
    /// The numbers below a limit.
    Lower,
    OutOfBand,
}

#[derive(Debug, Clone, Copy)]
struct Line {
    prefix: u8,
    range: u8,
    low: i32,
    kind: Kind,
}

#[derive(Debug, Clone)]
pub(super) struct Huffman {
    /// Lines that are used, by the length of their prefix.
    lines: Vec<Line>,
    /// For every length of a prefix its first code (B.3), and how many
    /// there are.
    first: Vec<(u64, usize)>,
}

impl Huffman {
    fn new(mut lines: Vec<Line>) -> Result<Self> {
        if lines.iter().any(|line| line.prefix > 32) {
            return Err(bad("a Huffman table has a code of more than 32 bits"));
        }
        lines.retain(|line| line.prefix > 0);
        lines.sort_by_key(|line| line.prefix);
        let mut first = vec![(0, 0); 33];
        let (mut code, mut before) = (0u64, 0);
        for (length, entry) in first.iter_mut().enumerate().skip(1) {
            code = (code + before as u64) * 2;
            before = lines.iter().filter(|line| usize::from(line.prefix) == length).count();
            *entry = (code, before);
            if code + before as u64 > 1 << length {
                return Err(bad("a Huffman table has more codes than possible"));
            }
        }
        Ok(Self { lines, first })
    }

    /// Codes for the numbers from 0, whose lengths are given.
    pub(super) fn from_lengths(lengths: &[u8]) -> Result<Self> {
        let line = |(i, prefix): (usize, &u8)| Line { prefix: *prefix, range: 0, low: i as i32, kind: Kind::Range };
        Self::new(lengths.iter().enumerate().map(line).collect())
    }

    /// A table segment (B.2).
    pub(super) fn read(data: &[u8]) -> Result<Self> {
        let mut reader = Reader::new(data);
        let flags = u32::from(reader.u8()?);
        let (low, high) = (reader.i32()?, reader.i32()?);
        let mut bits = BitReader::new(reader.rest());
        let mut read = |count: u32| {
            let value = bits.peek(count) as u8;
            bits.at += count as usize;
            if bits.is_over() { Err(bad("a Huffman table ends too early")) } else { Ok(value) }
        };
        let (prefix_size, range_size) = ((flags >> 1 & 7) + 1, (flags >> 4 & 7) + 1);
        let mut lines = Vec::new();
        let mut current = i64::from(low);
        while current < i64::from(high) {
            let (prefix, range) = (read(prefix_size)?, read(range_size)?);
            if range > 32 {
                return Err(bad("a range of a Huffman table is too large"));
            }
            lines.push(Line { prefix, range, low: current as i32, kind: Kind::Range });
            current += 1 << range;
        }
        lines.push(Line { prefix: read(prefix_size)?, range: 32, low: low.wrapping_sub(1), kind: Kind::Lower });
        lines.push(Line { prefix: read(prefix_size)?, range: 32, low: high, kind: Kind::Range });
        if flags & 1 == 1 {
            lines.push(Line { prefix: read(prefix_size)?, range: 0, low: 0, kind: Kind::OutOfBand });
        }
        Self::new(lines)
    }

    /// The standard table B.`number`.
    pub(super) fn standard(number: usize) -> Result<Self> {
        let table = number.checked_sub(1).and_then(|i| STANDARD.get(i));
        let (ranges, lower, upper, out_of_band) = table.ok_or_else(|| bad("an unknown Huffman table"))?;
        let line = |(low, prefix, range): &(i32, u8, u8)| Line {
            prefix: *prefix,
            range: *range,
            low: *low,
            kind: Kind::Range,
        };
        let mut lines: Vec<Line> = ranges.iter().map(line).collect();
        lines.extend(lower.map(|(low, prefix)| Line { prefix, range: 32, low, kind: Kind::Lower }));
        lines.extend(upper.map(|(low, prefix)| line(&(low, prefix, 32))));
        lines.extend(out_of_band.map(|prefix| Line { prefix, range: 0, low: 0, kind: Kind::OutOfBand }));
        Self::new(lines)
    }

    /// Reads a number; `None` is the value "out of band".
    pub(super) fn decode(&self, bits: &mut BitReader<'_>) -> Result<Option<i64>> {
        let (mut code, mut index) = (0u64, 0);
        for (first, count) in self.first.iter().skip(1) {
            code = code << 1 | u64::from(bits.bit());
            if let Some(i) = code.checked_sub(*first).filter(|i| *i < *count as u64) {
                let line = self.lines[index + i as usize];
                let high = bits.peek(u32::from(line.range / 2));
                bits.at += usize::from(line.range / 2);
                let rest = u32::from(line.range - line.range / 2);
                let offset = i64::from(high) << rest | i64::from(bits.peek(rest));
                bits.at += rest as usize;
                if bits.is_over() {
                    break;
                }
                return Ok(match line.kind {
                    Kind::Range => Some(i64::from(line.low) + offset),
                    Kind::Lower => Some(i64::from(line.low) - offset),
                    Kind::OutOfBand => None,
                });
            }
            index += count;
        }
        Err(bad("JBIG2 data has an unknown Huffman code, or ends too early"))
    }

    /// Reads a number where "out of band" is not permitted.
    pub(super) fn number(&self, bits: &mut BitReader<'_>) -> Result<i64> {
        self.decode(bits)?.ok_or_else(|| bad("JBIG2 data has no number where one is required"))
    }
}

/// Ranges with the lowest number, the length of the prefix and of the
/// offset; then the numbers up to a limit, those from a limit, and the
/// prefix of "out of band".
type Standard = (&'static [(i32, u8, u8)], Option<(i32, u8)>, Option<(i32, u8)>, Option<u8>);

/// Tables B.1 to B.15.
#[rustfmt::skip]
const STANDARD: [Standard; 15] = [
    (&[(0, 1, 4), (16, 2, 8), (272, 3, 16)], None, Some((65808, 3)), None),
    (&[(0, 1, 0), (1, 2, 0), (2, 3, 0), (3, 4, 3), (11, 5, 6)], None, Some((75, 6)), Some(6)),
    (&[(-256, 8, 8), (0, 1, 0), (1, 2, 0), (2, 3, 0), (3, 4, 3), (11, 5, 6)], Some((-257, 8)), Some((75, 7)), Some(6)),
    (&[(1, 1, 0), (2, 2, 0), (3, 3, 0), (4, 4, 3), (12, 5, 6)], None, Some((76, 5)), None),
    (&[(-255, 7, 8), (1, 1, 0), (2, 2, 0), (3, 3, 0), (4, 4, 3), (12, 5, 6)], Some((-256, 7)), Some((76, 6)), None),
    (&[(-2048, 5, 10), (-1024, 4, 9), (-512, 4, 8), (-256, 4, 7), (-128, 5, 6), (-64, 5, 5), (-32, 4, 5), (0, 2, 7),
       (128, 3, 7), (256, 3, 8), (512, 4, 9), (1024, 4, 10)], Some((-2049, 6)), Some((2048, 6)), None),
    (&[(-1024, 4, 9), (-512, 3, 8), (-256, 4, 7), (-128, 5, 6), (-64, 5, 5), (-32, 4, 5), (0, 4, 5), (32, 5, 5),
       (64, 5, 6), (128, 4, 7), (256, 3, 8), (512, 3, 9), (1024, 3, 10)], Some((-1025, 5)), Some((2048, 5)), None),
    (&[(-15, 8, 3), (-7, 9, 1), (-5, 8, 1), (-3, 9, 0), (-2, 7, 0), (-1, 4, 0), (0, 2, 1), (2, 5, 0), (3, 6, 0),
       (4, 3, 4), (20, 6, 1), (22, 4, 4), (38, 4, 5), (70, 5, 6), (134, 5, 7), (262, 6, 7), (390, 7, 8),
       (646, 6, 10)], Some((-16, 9)), Some((1670, 9)), Some(2)),
    (&[(-31, 8, 4), (-15, 9, 2), (-11, 8, 2), (-7, 9, 1), (-5, 7, 1), (-3, 4, 1), (-1, 3, 1), (1, 3, 1), (3, 5, 1),
       (5, 6, 1), (7, 3, 5), (39, 6, 2), (43, 4, 5), (75, 4, 6), (139, 5, 7), (267, 5, 8), (523, 6, 8), (779, 7, 9),
       (1291, 6, 11)], Some((-32, 9)), Some((3339, 9)), Some(2)),
    (&[(-21, 7, 4), (-5, 8, 0), (-4, 7, 0), (-3, 5, 0), (-2, 2, 2), (2, 5, 0), (3, 6, 0), (4, 7, 0), (5, 8, 0),
       (6, 2, 6), (70, 5, 5), (102, 6, 5), (134, 6, 6), (198, 6, 7), (326, 6, 8), (582, 6, 9), (1094, 6, 10),
       (2118, 7, 11)], Some((-22, 8)), Some((4166, 8)), Some(2)),
    (&[(1, 1, 0), (2, 2, 1), (4, 4, 0), (5, 4, 1), (7, 5, 1), (9, 5, 2), (13, 6, 2), (17, 7, 2), (21, 7, 3),
       (29, 7, 4), (45, 7, 5), (77, 7, 6)], None, Some((141, 7)), None),
    (&[(1, 1, 0), (2, 2, 0), (3, 3, 1), (5, 5, 0), (6, 5, 1), (8, 6, 1), (10, 7, 0), (11, 7, 1), (13, 7, 2),
       (17, 7, 3), (25, 7, 4), (41, 8, 5)], None, Some((73, 8)), None),
    (&[(1, 1, 0), (2, 3, 0), (3, 4, 0), (4, 5, 0), (5, 4, 1), (7, 3, 3), (15, 6, 1), (17, 6, 2), (21, 6, 3),
       (29, 6, 4), (45, 6, 5), (77, 7, 6)], None, Some((141, 7)), None),
    (&[(-2, 3, 0), (-1, 3, 0), (0, 1, 0), (1, 3, 0), (2, 3, 0)], None, None, None),
    (&[(-24, 7, 4), (-8, 6, 2), (-4, 5, 1), (-2, 4, 0), (-1, 3, 0), (0, 1, 0), (1, 3, 0), (2, 4, 0), (3, 5, 1),
       (5, 6, 2), (9, 7, 4)], Some((-25, 7)), Some((25, 7)), None),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn read(table: &Huffman, text: &str) -> Option<i64> {
        let mut bytes = vec![0u8; text.len().div_ceil(8)];
        for (i, bit) in text.bytes().enumerate() {
            bytes[i / 8] |= (bit - b'0') << (7 - i % 8);
        }
        let mut bits = BitReader::new(&bytes);
        let value = table.decode(&mut bits).unwrap();
        assert_eq!(bits.at, text.len(), "{text}");
        value
    }

    #[test]
    fn standard_tables_are_complete() {
        for (i, (ranges, lower, upper, out_of_band)) in STANDARD.iter().enumerate() {
            for pair in ranges.windows(2) {
                assert_eq!(pair[0].0 + (1 << pair[0].2), pair[1].0, "B.{}", i + 1);
            }
            let last = ranges[ranges.len() - 1];
            assert!(upper.is_none_or(|(low, _)| low == last.0 + (1 << last.2)));
            assert!(lower.is_none_or(|(low, _)| low == ranges[0].0 - 1));
            let prefixes = ranges.iter().map(|r| r.1).chain(lower.map(|l| l.1)).chain(upper.map(|u| u.1));
            let codes: u32 = prefixes.chain(*out_of_band).map(|length| 1 << (16 - length)).sum();
            assert_eq!(codes, 1 << 16, "B.{}", i + 1);
        }
        // Codes of the last lines, as printed in Annex B.
        for (table, code, value) in [
            (2, "111111", None),
            (3, "111110", None),
            (3, &format!("11111111{:032b}", 3), Some(-260)),
            (6, &format!("111111{:032b}", 5), Some(2053)),
            (8, "01", None),
            (9, "00", None),
            (10, "10", None),
            (13, "1111110000011", Some(80)),
            (14, "111", Some(2)),
            (15, "11111010001", Some(10)),
        ] {
            assert_eq!(read(&Huffman::standard(table).unwrap(), code), value, "B.{table} {code}");
        }
    }

    /// The example of B.4.
    #[test]
    fn coded_table() {
        let data = [0x42, 0, 0, 0, 0, 0, 1, 1, 0x10, 0x49, 0x23, 0x81, 0x80];
        let table = Huffman::read(&data).unwrap();
        assert_eq!(read(&table, "00101"), Some(5));
        assert_eq!(read(&table, "1000000001"), Some(17));
        assert_eq!(read(&table, &format!("111{:032b}", 2)), Some(65810));
        assert!(Huffman::read(&data[..11]).is_err());
        assert!(Huffman::from_lengths(&[1, 1, 1]).is_err());
        assert!(Huffman::standard(16).is_err());
    }
}
