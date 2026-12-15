//! Hint tables of linearized files (F.4), written and read.

use crate::linearize::Category;
use telchar_syntax::{Dictionary, Error, ErrorKind, Result, Stream};
use std::collections::BTreeMap;

/// Denominator for the positions of shared objects in page contents
/// (Table F.3 item 13). Finer steps would be meaningless (Table F.4 NOTE).
pub(crate) const DENOMINATOR: u32 = 16;

/// Writes fields of any width, high-order bit first (F.4.1).
#[derive(Debug, Default)]
struct Bits {
    out: Vec<u8>,
    used: u32,
}

impl Bits {
    fn push(&mut self, value: u32, width: u32) {
        for bit in (0..width).rev() {
            if self.used == 0 {
                self.out.push(0);
            }
            if let Some(last) = self.out.last_mut() {
                *last |= ((value >> bit & 1) as u8) << (7 - self.used);
            }
            self.used = (self.used + 1) % 8;
        }
    }

    fn column(&mut self, values: impl IntoIterator<Item = u32>, width: u32) {
        values.into_iter().for_each(|v| self.push(v, width));
    }

    /// Every hint table begins at a byte boundary.
    fn finish(self) -> Vec<u8> {
        self.out
    }
}

fn width(value: u32) -> u32 {
    32 - value.leading_zeros()
}

/// The least value, and the number of bits for the difference to the
/// greatest.
fn range(values: impl Iterator<Item = u32> + Clone) -> (u32, u32) {
    let least = values.clone().min().unwrap_or(0);
    (least, width(values.max().unwrap_or(0) - least))
}

/// Adjacent objects: number and location of the first, count and length.
/// Locations ignore the hint stream (F.4.1).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Group {
    pub(crate) number: u32,
    pub(crate) location: u32,
    pub(crate) count: u32,
    pub(crate) length: u32,
}

/// The measurements of a page for Tables F.3 and F.4.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PageHint {
    pub(crate) objects: u32,
    pub(crate) length: u32,
    pub(crate) content_offset: u32,
    pub(crate) content_length: u32,
    /// Shared object identifiers and numerators.
    pub(crate) shared: Vec<(u32, u32)>,
}

/// Everything that the hint tables state.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Hints {
    /// The location of the first page's page object.
    pub(crate) first_location: u32,
    pub(crate) pages: Vec<PageHint>,
    /// The number of objects and the length of each group of the first page,
    /// and of the shared objects section.
    pub(crate) first_groups: Vec<(u32, u32)>,
    pub(crate) shared_groups: Vec<(u32, u32)>,
    /// Number and location of the first object of that section.
    pub(crate) shared: (u32, u32),
    pub(crate) categories: BTreeMap<Category, (Group, Vec<u32>)>,
    /// The embedded file streams: object number and length.
    pub(crate) files: Vec<(u32, u32)>,
}

impl Hints {
    /// The hint stream (F.3.6) before compression.
    pub(crate) fn stream(&self) -> Stream {
        let mut data = self.page_table();
        let mut dict = Dictionary::new();
        let mut add = |key: &'static str, table: Vec<u8>| {
            dict.set(key, data.len());
            data.extend(table);
        };
        add("S", self.shared_table());
        for (key, category) in [
            ("O", Category::Outline),
            ("E", Category::Destinations),
            ("V", Category::Form),
            ("I", Category::Information),
            ("C", Category::Structure),
            ("L", Category::PageLabels),
        ] {
            let Some((group, references)) = self.categories.get(&category) else { continue };
            let mut bits = Bits::default();
            bits.column([group.number, group.location, group.count, group.length], 32);
            if matches!(category, Category::Form | Category::Structure) {
                bits.push(references.len() as u32, 32);
                let size = width(references.iter().copied().max().unwrap_or(0));
                bits.push(size, 16);
                bits.column(references.iter().copied(), size);
            }
            add(key, bits.finish());
        }
        if !self.files.is_empty() {
            add("B", self.file_table());
        }
        Stream::new(dict, data)
    }

    /// Tables F.3 and F.4.
    fn page_table(&self) -> Vec<u8> {
        let pages = &self.pages;
        let (objects, object_bits) = range(pages.iter().map(|p| p.objects));
        let (length, length_bits) = range(pages.iter().map(|p| p.length));
        let (offset, offset_bits) = range(pages.iter().map(|p| p.content_offset));
        let (content, content_bits) = range(pages.iter().map(|p| p.content_length));
        let references = || pages.iter().flat_map(|p| &p.shared);
        let shared_bits = width(pages.iter().map(|p| p.shared.len() as u32).max().unwrap_or(0));
        let identifier_bits = width(references().map(|r| r.0).max().unwrap_or(0));
        let numerator_bits = width(references().map(|r| r.1).max().unwrap_or(0));
        let mut bits = Bits::default();
        for (value, size) in [
            (objects, 32),
            (self.first_location, 32),
            (object_bits, 16),
            (length, 32),
            (length_bits, 16),
            (offset, 32),
            (offset_bits, 16),
            (content, 32),
            (content_bits, 16),
            (shared_bits, 16),
            (identifier_bits, 16),
            (numerator_bits, 16),
            (DENOMINATOR, 16),
        ] {
            bits.push(value, size);
        }
        bits.column(pages.iter().map(|p| p.objects - objects), object_bits);
        bits.column(pages.iter().map(|p| p.length - length), length_bits);
        bits.column(pages.iter().map(|p| p.shared.len() as u32), shared_bits);
        bits.column(references().map(|r| r.0), identifier_bits);
        bits.column(references().map(|r| r.1), numerator_bits);
        bits.column(pages.iter().map(|p| p.content_offset - offset), offset_bits);
        bits.column(pages.iter().map(|p| p.content_length - content), content_bits);
        bits.finish()
    }

    /// Tables F.5 and F.6.
    fn shared_table(&self) -> Vec<u8> {
        let groups: Vec<(u32, u32)> = self.first_groups.iter().chain(&self.shared_groups).copied().collect();
        let (least, length_bits) = range(groups.iter().map(|g| g.1));
        let count_bits = width(groups.iter().map(|g| g.0).max().unwrap_or(0));
        let mut bits = Bits::default();
        let first_groups = self.first_groups.len() as u32;
        bits.column([self.shared.0, self.shared.1, first_groups, groups.len() as u32], 32);
        bits.push(count_bits, 16);
        bits.push(least, 32);
        bits.push(length_bits, 16);
        bits.column(groups.iter().map(|g| g.1 - least), length_bits);
        // No signatures.
        bits.column(groups.iter().map(|_| 0), 1);
        bits.column(groups.iter().map(|g| g.0 - 1), count_bits);
        bits.finish()
    }

    /// Tables F.11 and F.12.
    fn file_table(&self) -> Vec<u8> {
        let location = self.categories.get(&Category::EmbeddedFiles).map_or(0, |(g, _)| g.location);
        let number_bits = width(self.files.iter().map(|f| f.0).max().unwrap_or(0));
        let length_bits = width(self.files.iter().map(|f| f.1).max().unwrap_or(0));
        let mut bits = Bits::default();
        bits.column([self.files[0].0, location, self.files.len() as u32], 32);
        bits.column([number_bits, 1, length_bits, 0], 16);
        bits.column(self.files.iter().map(|f| f.0), number_bits);
        bits.column(self.files.iter().map(|_| 1), 1);
        bits.column(self.files.iter().map(|f| f.1), length_bits);
        bits.finish()
    }
}

/// Reads fields of any width. `None` at the end of the data.
struct BitReader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8], offset: Option<i64>) -> Result<Self> {
        let offset = offset.and_then(|o| usize::try_from(o).ok()).filter(|&o| o <= data.len());
        let offset = offset.ok_or_else(|| bad("the position of a hint table is missing or outside of the stream"))?;
        Ok(Self { data: &data[offset..], at: 0 })
    }

    fn take(&mut self, width: u32) -> Result<u32> {
        if width > 32 {
            return Err(bad("a field of a hint table is wider than 32 bits"));
        }
        let mut value = 0;
        for _ in 0..width {
            let byte = self.data.get(self.at / 8).ok_or_else(|| bad("a hint table is truncated"))?;
            value = value << 1 | u32::from(byte >> (7 - self.at % 8) & 1);
            self.at += 1;
        }
        Ok(value)
    }

    /// `count` numbers, each with `least` added.
    fn column(&mut self, count: usize, width: u32, least: u32) -> Result<Vec<u32>> {
        // Fields without bits need no data, so the count needs a limit.
        if count > MAX_ENTRIES {
            return Err(bad("a hint table has too many entries"));
        }
        let sum = |v: u32| v.checked_add(least).ok_or_else(|| bad("a value of a hint table overflows"));
        (0..count).map(|_| self.take(width).and_then(sum)).collect()
    }
}

/// The greatest number of indirect objects (Annex C.2 of older editions).
const MAX_ENTRIES: usize = 8_388_607;

fn bad(message: &str) -> Error {
    Error::new(ErrorKind::InvalidStream, message)
}

impl Hints {
    /// Reads the page offset and shared object hint tables. `pages` is the
    /// number of pages. The result has no other tables.
    pub(crate) fn read(dict: &Dictionary, data: &[u8], pages: usize) -> Result<Self> {
        let mut bits = BitReader::new(data, Some(0))?;
        let objects = bits.take(32)?;
        let first_location = bits.take(32)?;
        let object_bits = bits.take(16)?;
        let (length, length_bits) = (bits.take(32)?, bits.take(16)?);
        let (offset, offset_bits) = (bits.take(32)?, bits.take(16)?);
        let (content, content_bits) = (bits.take(32)?, bits.take(16)?);
        let (shared_bits, identifier_bits, numerator_bits) = (bits.take(16)?, bits.take(16)?, bits.take(16)?);
        let _denominator = bits.take(16)?;
        let object_counts = bits.column(pages, object_bits, objects)?;
        let lengths = bits.column(pages, length_bits, length)?;
        let counts = bits.column(pages, shared_bits, 0)?;
        let total = counts.iter().map(|&c| c as usize).sum();
        let identifiers = bits.column(total, identifier_bits, 0)?;
        let numerators = bits.column(total, numerator_bits, 0)?;
        let offsets = bits.column(pages, offset_bits, offset)?;
        let content_lengths = bits.column(pages, content_bits, content)?;
        let mut references = identifiers.into_iter().zip(numerators);
        let pages = (0..pages)
            .map(|i| PageHint {
                objects: object_counts[i],
                length: lengths[i],
                content_offset: offsets[i],
                content_length: content_lengths[i],
                shared: references.by_ref().take(counts[i] as usize).collect(),
            })
            .collect();

        let mut bits = BitReader::new(data, dict.get_integer("S"))?;
        let shared = (bits.take(32)?, bits.take(32)?);
        let (first, all) = (bits.take(32)? as usize, bits.take(32)? as usize);
        let count_bits = bits.take(16)?;
        let (length, length_bits) = (bits.take(32)?, bits.take(16)?);
        if first > all {
            return Err(bad("the shared object hint table has fewer entries than its first part"));
        }
        let lengths = bits.column(all, length_bits, length)?;
        let signatures = bits.column(all, 1, 0)?;
        for _ in signatures.iter().filter(|&&s| s == 1) {
            bits.column(4, 32, 0)?;
        }
        let counts = bits.column(all, count_bits, 1)?;
        let mut first_groups: Vec<(u32, u32)> = counts.into_iter().zip(lengths).collect();
        let shared_groups = first_groups.split_off(first);
        Ok(Self { first_location, pages, first_groups, shared_groups, shared, ..Self::default() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bit_fields() {
        let mut bits = Bits::default();
        bits.push(0b101, 3);
        bits.push(0x1234, 16);
        bits.push(7, 0);
        bits.push(1, 1);
        assert_eq!(bits.finish(), [0b1010_0010, 0b0100_0110, 0b1001_0000]);
        assert_eq!((width(0), width(1), width(255), width(256), width(u32::MAX)), (0, 1, 8, 9, 32));
        assert_eq!(range([7, 4, 12].into_iter()), (4, 4));
        assert_eq!(range([7, 7].into_iter()), (7, 0));
    }

    #[test]
    fn tables_round_trip() {
        let page = |objects, length, shared| PageHint {
            objects,
            length,
            content_offset: length / 3,
            content_length: length / 7,
            shared,
        };
        let hints = Hints {
            first_location: 1234,
            pages: vec![page(9, 70_000, vec![]), page(2, 300, vec![(0, 3), (5, 17)]), page(3, 301, vec![(6, 0)])],
            first_groups: vec![(4, 100), (1, 2000)],
            shared_groups: vec![(1, 7); 5],
            shared: (77, 8888),
            ..Hints::default()
        };
        let stream = hints.stream();
        assert_eq!(Hints::read(&stream.dict, &stream.data, 3).unwrap(), hints);
        for end in 0..stream.data.len() {
            assert!(Hints::read(&stream.dict, &stream.data[..end], 3).is_err(), "{end}");
        }
        assert!(Hints::read(&Dictionary::new(), &stream.data, 3).is_err());
        assert!(Hints::read(&stream.dict, &stream.data, usize::MAX).is_err());
    }
}
