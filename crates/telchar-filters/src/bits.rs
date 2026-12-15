//! Reading and writing bits, high bit first.

/// Bits of a slice. Behind its end, zeros follow; [`BitReader::is_over`]
/// tells whether some of these were used.
#[derive(Debug, Clone)]
pub(crate) struct BitReader<'a> {
    data: &'a [u8],
    /// In bits.
    pub(crate) at: usize,
}

impl<'a> BitReader<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    pub(crate) fn len(&self) -> usize {
        self.data.len() * 8
    }

    /// Whether more was read than there is.
    pub(crate) fn is_over(&self) -> bool {
        self.at > self.len()
    }

    /// The next `n` bits, at most 24, without reading them.
    pub(crate) fn peek(&self, n: u32) -> u32 {
        let byte = self.at / 8;
        let word = (0..4).fold(0, |word, i| word << 8 | u32::from(self.data.get(byte + i).copied().unwrap_or(0)));
        if n == 0 { 0 } else { (word << (self.at % 8)) >> (32 - n) }
    }

    pub(crate) fn bit(&mut self) -> bool {
        let bit = self.peek(1) == 1;
        self.at += 1;
        bit
    }

    pub(crate) fn align(&mut self) {
        self.at = self.at.next_multiple_of(8);
    }

    /// How many zeros follow in the data. `None`: only zeros follow.
    pub(crate) fn zeros(&self) -> Option<usize> {
        let mut at = self.at;
        while at < self.len() {
            let byte = self.data[at / 8] << (at % 8);
            if byte != 0 {
                return Some(at + byte.leading_zeros() as usize - self.at);
            }
            at = (at / 8 + 1) * 8;
        }
        None
    }
}

#[derive(Debug, Default)]
pub(crate) struct BitWriter {
    pub(crate) data: Vec<u8>,
    /// Free bits in the last byte.
    free: u32,
}

impl BitWriter {
    /// Writes the `length` low bits of `code`.
    pub(crate) fn push(&mut self, code: u32, length: u32) {
        for i in (0..length).rev() {
            if self.free == 0 {
                self.data.push(0);
                self.free = 8;
            }
            self.free -= 1;
            if let Some(last) = self.data.last_mut() {
                *last |= ((code >> i & 1) as u8) << self.free;
            }
        }
    }

    /// Adds zeros until `length` more bits end at a byte boundary.
    pub(crate) fn align_before(&mut self, length: u32) {
        let gap = (self.free + 8 - length % 8) % 8;
        self.push(0, gap);
    }
}
