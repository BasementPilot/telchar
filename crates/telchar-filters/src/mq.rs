//! The MQ decoder: adaptive binary arithmetic coding as used by JBIG2
//! (ITU-T T.88, Annex E) and JPEG 2000 (ITU-T T.800, Annex C).

/// Qe, the next state after the more and the less probable symbol, and
/// whether the latter exchanges their roles (T.88, Table E.1).
const STATES: [(u32, u8, u8, bool); 47] = [
    (0x5601, 1, 1, true),
    (0x3401, 2, 6, false),
    (0x1801, 3, 9, false),
    (0x0AC1, 4, 12, false),
    (0x0521, 5, 29, false),
    (0x0221, 38, 33, false),
    (0x5601, 7, 6, true),
    (0x5401, 8, 14, false),
    (0x4801, 9, 14, false),
    (0x3801, 10, 14, false),
    (0x3001, 11, 17, false),
    (0x2401, 12, 18, false),
    (0x1C01, 13, 20, false),
    (0x1601, 29, 21, false),
    (0x5601, 15, 14, true),
    (0x5401, 16, 14, false),
    (0x5101, 17, 15, false),
    (0x4801, 18, 16, false),
    (0x3801, 19, 17, false),
    (0x3401, 20, 18, false),
    (0x3001, 21, 19, false),
    (0x2801, 22, 19, false),
    (0x2401, 23, 20, false),
    (0x2201, 24, 21, false),
    (0x1C01, 25, 22, false),
    (0x1801, 26, 23, false),
    (0x1601, 27, 24, false),
    (0x1401, 28, 25, false),
    (0x1201, 29, 26, false),
    (0x1101, 30, 27, false),
    (0x0AC1, 31, 28, false),
    (0x09C1, 32, 29, false),
    (0x08A1, 33, 30, false),
    (0x0521, 34, 31, false),
    (0x0441, 35, 32, false),
    (0x02A1, 36, 33, false),
    (0x0221, 37, 34, false),
    (0x0141, 38, 35, false),
    (0x0111, 39, 36, false),
    (0x0085, 40, 37, false),
    (0x0049, 41, 38, false),
    (0x0025, 42, 39, false),
    (0x0015, 43, 40, false),
    (0x0009, 44, 41, false),
    (0x0005, 45, 42, false),
    (0x0001, 45, 43, false),
    (0x5601, 46, 46, false),
];

/// The state of a context: its index in the table, and the more probable
/// symbol in the lowest bit.
pub(crate) type Context = u8;

/// How many bytes behind the end may be read. A little is normal, as
/// encoders omit trailing bytes; much more means that data are missing.
const MOST_MISSING: usize = 1024;

#[derive(Debug, Clone)]
pub(crate) struct MqDecoder<'a> {
    data: &'a [u8],
    /// The last byte that was read.
    at: usize,
    c: u32,
    a: u32,
    count: u32,
    missing: usize,
}

impl<'a> MqDecoder<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        let mut decoder = Self { data, at: 0, c: 0, a: 0x8000, count: 0, missing: 0 };
        decoder.c = u32::from(decoder.byte(0)) << 16;
        decoder.read_byte();
        decoder.c <<= 7;
        decoder.count -= 7;
        decoder
    }

    /// Behind the end, the data continue like behind a marker.
    fn byte(&self, at: usize) -> u8 {
        self.data.get(at).copied().unwrap_or(0xFF)
    }

    /// Whether far more was decoded than there are data for.
    pub(crate) fn is_over(&self) -> bool {
        self.missing > MOST_MISSING
    }

    fn read_byte(&mut self) {
        let next = u32::from(self.byte(self.at + 1));
        if self.byte(self.at) != 0xFF {
            self.at += 1;
            self.c += next << 8;
            self.count = 8;
        } else if next > 0x8F {
            self.c += 0xFF00;
            self.count = 8;
            self.missing += 1;
        } else {
            // The byte contains a stuffed bit.
            self.at += 1;
            self.c += next << 9;
            self.count = 7;
        }
    }

    /// Decodes one decision.
    pub(crate) fn decode(&mut self, context: &mut Context) -> u32 {
        let (qe, after_more, after_less, exchange) = STATES[usize::from(*context >> 1) % STATES.len()];
        let more = *context & 1;
        self.a -= qe;
        let lower = self.c >> 16 < qe;
        if !lower {
            self.c -= qe << 16;
            if self.a & 0x8000 != 0 {
                return u32::from(more);
            }
        }
        // The smaller interval belongs to the less probable symbol.
        let is_more = lower == (self.a < qe);
        if lower {
            self.a = qe;
        }
        let symbol = if is_more { more } else { 1 - more };
        *context = match is_more {
            true => after_more << 1 | more,
            false => after_less << 1 | (more ^ u8::from(exchange)),
        };
        while self.a & 0x8000 == 0 {
            if self.count == 0 {
                self.read_byte();
            }
            self.a <<= 1;
            self.c <<= 1;
            self.count -= 1;
        }
        u32::from(symbol)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// T.88, H.2.
    #[test]
    fn test_sequence() {
        let coded = [
            0x84, 0xC7, 0x3B, 0xFC, 0xE1, 0xA1, 0x43, 0x04, 0x02, 0x20, 0x00, 0x00, 0x41, 0x0D, 0xBB, 0x86, 0xF4, 0x31,
            0x7F, 0xFF, 0x88, 0xFF, 0x37, 0x47, 0x1A, 0xDB, 0x6A, 0xDF, 0xFF, 0xAC,
        ];
        let plain = [
            0x00, 0x02, 0x00, 0x51, 0x00, 0x00, 0x00, 0xC0, 0x03, 0x52, 0x87, 0x2A, 0xAA, 0xAA, 0xAA, 0xAA, 0x82, 0xC0,
            0x20, 0x00, 0xFC, 0xD7, 0x9E, 0xF6, 0xBF, 0x7F, 0xED, 0x90, 0x4F, 0x46, 0xA3, 0xBF,
        ];
        let (mut decoder, mut context) = (MqDecoder::new(&coded), 0);
        for byte in plain {
            assert_eq!((0..8).fold(0, |v, _| v << 1 | decoder.decode(&mut context)), byte);
        }
        assert!(!decoder.is_over());
        (0..1_000_000).for_each(|_| {
            decoder.decode(&mut context);
        });
        assert!(decoder.is_over() || context >> 1 > 40);
    }
}
